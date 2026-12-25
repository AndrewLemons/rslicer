use rslicer_config::CustomGcodeKind;
use rslicer_config::enums::{InfillPattern, LiftSurfaces, LiftType};
use rslicer_gcode::variables::{Event, MachineVariables, RoleChange, Templates};
use rslicer_gcode::{Cmd, Line, LineFlags, MAX_CUSTOM, Mark};
use rslicer_geometry::{Point, Segment, UNITS_PER_MM, Vector, mm_to_units, units_to_mm};
use rslicer_print::{ChainBuf, FilamentId, LayerId, ObjectId, PathRef, Role, SliceError};

use super::picture::Picture;
use super::schedule::failed;
use super::speeds::{Pace, Settings};
use super::surroundings::{Prepared, Surroundings};
use super::{Input, Object};
use crate::overhang::Knot;
use crate::travel::{Nozzle, Obstacles, Purpose, Retraction};

/// Changes of speed up to this many mm/s are not worth a command.
const SAME_SPEED: f64 = 1.0;
/// Speeds are written as numbers that differ by up to so many mm/s from what they should be.
const ROUNDING: f64 = 1e-3;
/// Line widths that differ less than this many mm are not announced.
const SAME_WIDTH: f32 = 0.005;

/// Where lines belong and what is around them.
#[derive(Clone, Copy)]
pub(super) struct Site<'a> {
    pub settings: Settings<'a>,
    pub prepared: &'a Prepared,
    /// From the toolpaths to the plate.
    pub shift: Vector,
    pub object: Option<(&'a Object, &'a Surroundings)>,
    pub layer: Option<LayerId>,
    pub is_support: bool,
    /// The part of the lines' height that is printed, for filaments that take turns within a layer.
    pub share: Option<[f32; 2]>,
}

/// Turns lines into moves, with all that has to happen between them.
pub(super) struct Writer<'a> {
    pub input: &'a Input,
    pub nozzle: Nozzle,
    pub templates: Templates<'a>,
    /// Counts all layers from zero, or -1 before the first.
    pub layer: i32,
    /// mm
    pub layer_z: f64,
    pub max_layer_z: f64,
    pub is_first_layer: bool,
    /// The next travel goes straight to its target.
    pub goes_straight: bool,
    /// Loops end a bit before their start. Not in a spiral, which has no seam.
    pub clips_loops: bool,
    /// Extruded so far in mm³, by filament.
    pub extruded: Vec<f64>,
    /// By extruder.
    obstacles: Vec<Obstacles>,
    /// Where the last line belongs, with its shift.
    last_place: Option<(ObjectId, Vector)>,
    last_role: Option<Role>,
    /// The same without gap fill, which the choice of lifts leaves out.
    last_main_role: Option<Role>,
    /// Labels that the next travel writes: of the object that is done, and of the next one.
    done: Option<u32>,
    next: Option<u32>,
    /// The printer can leave out objects.
    can_skip: bool,
    /// To be taken once the nozzle gets to a certain point.
    pub picture: Option<Picture>,
    /// What the next change of filament is for, see [`Printer::objects_to_flush_for`](super::layers::Printer).
    pub flushed_for: Option<String>,
    /// For the chain being printed, to save allocations.
    pub buf: ChainBuf,
}

/// Names that templates know line types by.
// Orca: GCode.cpp::GCode::extrusion_role_to_string_for_parser
const fn role_name(role: Option<Role>) -> &'static str {
    match role {
        Some(Role::InnerWall) => "Perimeter",
        Some(Role::OuterWall) => "ExternalPerimeter",
        Some(Role::OverhangWall) => "OverhangPerimeter",
        Some(Role::SparseInfill) => "InternalInfill",
        Some(Role::SolidInfill) => "SolidInfill",
        Some(Role::TopSurface) => "TopSolidInfill",
        Some(Role::BottomSurface) => "BottomSurface",
        Some(Role::Bridge | Role::InternalBridge) => "BridgeInfill",
        Some(Role::GapFill) => "GapFill",
        Some(Role::Ironing) => "Ironing",
        Some(Role::Skirt) => "Skirt",
        Some(Role::Brim) => "Brim",
        Some(Role::Support) => "SupportMaterial",
        Some(Role::SupportInterface) => "SupportMaterialInterface",
        Some(Role::SupportTransition) => "SupportTransition",
        Some(Role::PrimeTower) => "WipeTower",
        Some(Role::Custom) | None => "Mixed",
    }
}

impl<'a> Writer<'a> {
    pub fn new(input: &'a Input, nozzle: Nozzle, templates: Templates<'a>) -> Self {
        Self {
            input,
            nozzle,
            templates,
            layer: -1,
            layer_z: 0.0,
            max_layer_z: 0.0,
            is_first_layer: true,
            goes_straight: false,
            clips_loops: true,
            extruded: vec![0.0; input.tools.filament_count()],
            obstacles: Obstacles::of(&input.config),
            last_place: None,
            last_role: None,
            last_main_role: None,
            done: None,
            next: None,
            can_skip: input.can_skip_objects(),
            picture: None,
            flushed_for: None,
            buf: ChainBuf::default(),
        }
    }

    pub fn filament(&self) -> usize {
        self.nozzle.filament().unwrap_or(0)
    }

    fn failed(&self, reason: impl ToString) -> SliceError {
        failed(u32::try_from(self.layer).ok().map(LayerId), reason)
    }

    fn machine(&self) -> MachineVariables {
        let densities = &self.input.config.filament.filament_density;
        let weight = |(f, volume): (usize, &f64)| volume * densities.at(f) * 0.001;
        let extruded_weight: Vec<f64> = self.extruded.iter().enumerate().map(weight).collect();
        MachineVariables {
            zhop: self.nozzle.lift_height(),
            extruded_volume: self.extruded.clone(),
            extruded_volume_total: self.extruded.iter().sum(),
            extruded_weight_total: extruded_weight.iter().sum(),
            extruded_weight,
        }
    }

    /// g
    pub fn weight(&self) -> f64 {
        self.machine().extruded_weight_total
    }

    /// Whether there may be more custom G-code. Each piece is limited, so it is enough to look before the next one.
    fn check_custom(&self) -> Result<(), SliceError> {
        if self.nozzle.custom_size() <= MAX_CUSTOM {
            return Ok(());
        }
        Err(self
            .failed("the custom G-code of the printer, the filaments and the layers is too long for a print"))
    }

    /// Fills in a template without adding its G-code.
    pub fn render<E: Event>(&mut self, name: &str, source: &str, event: &E) -> Result<String, SliceError> {
        if source.is_empty() {
            return Ok(String::new());
        }
        self.check_custom()?;
        let (machine, filament) = (self.machine(), self.filament());
        let mut tracked = self.nozzle.tracked();
        let text = self.templates.render(name, source, event, &machine, &mut tracked, filament);
        let text = text.map_err(|error| self.failed(error))?;
        self.nozzle.set_tracked(&tracked);
        Ok(text)
    }

    /// Fills in a template and adds its G-code.
    pub fn custom<E: Event>(&mut self, name: &str, source: &str, event: &E) -> Result<(), SliceError> {
        let text = self.render(name, source, event)?;
        self.nozzle.custom(&text);
        Ok(())
    }

    /// Adds a pause or the user's own G-code.
    // Orca: GCode.cpp::ProcessLayer::emit_custom_gcode_per_print_z
    pub fn insert(&mut self, index: usize) -> Result<(), SliceError> {
        let input = self.input;
        let item = &input.custom_gcode.items[index];
        let templates = &input.config.templates;
        match item.kind {
            CustomGcodeKind::Unknown => return Ok(()),
            CustomGcodeKind::Pause => self.nozzle.push(Cmd::Mark(Mark::Pause)),
            _ => self.nozzle.push(Cmd::Mark(Mark::CustomGcode)),
        }
        match item.kind {
            CustomGcodeKind::Pause => self.custom("machine_pause_gcode", &templates.machine_pause_gcode, &()),
            CustomGcodeKind::Template => {
                self.custom("template_custom_gcode", &templates.template_custom_gcode, &())
            }
            CustomGcodeKind::Custom => {
                self.check_custom()?;
                self.nozzle.custom(&item.extra);
                Ok(())
            }
            // What else an item says is not for the printer.
            CustomGcodeKind::ColorChange | CustomGcodeKind::ToolChange | CustomGcodeKind::Unknown => Ok(()),
        }
    }

    /// The lines that follow belong to the object with this label.
    pub fn begin_object(&mut self, label: u32) {
        self.next = Some(label);
    }

    pub fn end_object(&mut self, label: u32) {
        // An object that never got a line has not begun.
        if self.next.take().is_none() {
            self.done = Some(label);
        }
    }

    /// Whether the printer still counts what comes as part of an object that is done, and could leave it out.
    pub fn is_in_object(&self) -> bool {
        self.can_skip && self.done.is_some()
    }

    // Orca: GCodeWriter.cpp::GCodeWriter::add_object_change_labels
    pub fn write_labels(&mut self) {
        if self.can_skip && (self.done.is_some() || self.next.is_some()) {
            // The same on both sides of an object, or too much or too little would come out after one that is left out.
            self.nozzle.level_filament();
        }
        if let Some(id) = self.done.take() {
            self.nozzle.push(Cmd::Object { id, start: false });
        }
        if let Some(id) = self.next.take() {
            self.nozzle.push(Cmd::Object { id, start: true });
        }
    }

    /// Whether the filament is to be pulled back before a travel, and how the nozzle lifts then. The way is relative to
    /// the toolpaths of the site.
    // Orca: GCode.cpp::GCode::needs_retraction
    fn needs_retraction(&self, way: &[Point], role: Role, site: &Site<'_>) -> Option<LiftType> {
        let motion = self.nozzle.motion();
        let length: f64 = way.windows(2).map(|w| w[0].distance(w[1])).sum();
        if length < motion.min_travel {
            return None;
        }
        let leaves_wall = matches!(self.last_role, Some(Role::OuterWall | Role::OverhangWall));
        if !leaves_wall && let Some((object, around)) = site.object {
            let is_body = matches!(role, Role::Support | Role::SupportTransition);
            if is_body && site.is_support && around.is_in_support(way) {
                return None;
            }
            let hidden = !role.is_wall()
                && self.input.config.retraction.reduce_infill_retraction
                && site.settings.region.infill.sparse_infill_density.0 > 0.0
                && !site.is_support
                && site.layer.is_some_and(|layer| around.hides(object, layer, way));
            if hidden {
                return None;
            }
        }
        if motion.lift_kind != LiftType::Auto {
            return Some(motion.lift_kind);
        }
        // Rise at once where the start of the travel could hit something, and on the way otherwise.
        let highest = self.input.config.retraction.z_hop.iter().copied().fold(0.0, f64::max);
        let rising = highest / motion.lift_slope.tan() * UNITS_PER_MM;
        let (a, b) = (way[0], way[1]);
        let end = if a.distance(b) > rising { a.lerp(b, rising / a.distance(b)) } else { b };
        let start = Segment::new(a + site.shift, end + site.shift);
        let crosses = site.prepared.crosses_overhang(self.input, start);
        Some(if crosses { LiftType::Spiral } else { LiftType::Slope })
    }

    /// Whether settings allow lifting after the last line.
    fn may_lift(&self, purpose: Purpose) -> bool {
        let motion = self.nozzle.motion();
        let retracts = purpose == Purpose::FilamentChange
            || motion.retraction[0] > 0.0
            || self.input.config.retraction.use_firmware_retraction;
        let on_top = matches!(self.last_main_role, Some(Role::TopSurface | Role::Ironing));
        retracts
            && match motion.lift_surfaces {
                LiftSurfaces::All => true,
                LiftSurfaces::BottomOnly => self.layer == 0,
                LiftSurfaces::TopOnly => on_top,
                LiftSurfaces::TopAndBottom => self.layer == 0 || on_top,
            }
    }

    /// Pulls filament back before going somewhere to print `next`.
    // Orca: GCode.cpp::GCode::retract
    pub fn retract(
        &mut self,
        site: &Settings<'_>,
        purpose: Purpose,
        kind: LiftType,
        now: bool,
        next: Option<Role>,
    ) {
        let seam = &site.region.seam;
        let wipe_speed = match seam.role_based_wipe_speed {
            true => f64::from(self.nozzle.state().feedrate) / 60.0,
            false => seam.wipe_speed.over(self.nozzle.motion().travel_speed),
        };
        // Hilbert curves start right where the last one ended.
        let shells = &site.region.shells;
        let continues = self.is_first_layer && shells.bottom_surface_pattern == InfillPattern::HilbertCurve
            || next == Some(Role::TopSurface) && shells.top_surface_pattern == InfillPattern::HilbertCurve;
        let lift = self.may_lift(purpose).then_some(kind);
        self.nozzle.retract(Retraction { purpose, lift, lift_now: now, wipe_speed, rest: !continues });
    }

    /// Prepares a lift for when there is no filament to pull back.
    pub fn lift(&mut self, kind: LiftType) {
        if self.may_lift(Purpose::FilamentChange) {
            self.nozzle.lift(kind, false);
        }
    }

    /// Goes to a point on the plate to print `role` there, `z` units high or at the height of the layer.
    // Orca: GCode.cpp::GCode::travel_to
    pub fn travel(&mut self, to: Point, role: Role, z: Option<i32>, site: &Site<'_>) {
        let from = self.nozzle.last_position();
        let is_short = from.distance(to) < self.nozzle.motion().min_travel;
        let (acceleration, jerk) = site.settings.travel_dynamics(role, is_short);
        self.nozzle.set_dynamics(acceleration, jerk, true);
        let avoids_walls = !std::mem::take(&mut self.goes_straight) && self.stays_in(site);
        let height = z.unwrap_or(self.nozzle.layer_z());
        let mut way = self.way(from, to, height, avoids_walls, site);
        if let Some(kind) = self.needs_retraction(&way, role, site) {
            self.retract(&site.settings, Purpose::Travel, kind, false, Some(role));
            // Wiping moves the nozzle, and lifting may get it over something.
            way = self.way(self.nozzle.last_position(), to, height, avoids_walls, site);
        } else {
            self.nozzle.set_wipe([]);
        }
        self.write_labels();
        way.iter_mut().for_each(|p| *p += site.shift);
        self.nozzle.travel(&way[1..], z);
    }

    /// Whether the last line belongs to the same copy of the same object.
    fn stays_in(&self, site: &Site<'_>) -> bool {
        let last = self.last_place.filter(|_| self.nozzle.position().is_some());
        last.zip(site.object)
            .is_some_and(|((id, shift), (object, _))| (id, shift) == (object.context.id, site.shift))
    }

    /// The way between two points on the plate, up to `height`. The result is relative to the site.
    fn way(
        &mut self,
        from: Point,
        to: Point,
        height: i32,
        avoids_walls: bool,
        site: &Site<'_>,
    ) -> Vec<Point> {
        let back = Vector::new(-site.shift.x, -site.shift.y);
        let (a, b) = (from + back, to + back);
        let inside = site.object.filter(|_| avoids_walls);
        let mut way = inside.and_then(|(object, around)| around.detour(object, a, b)).unwrap_or(vec![a, b]);
        way.iter_mut().for_each(|p| *p += site.shift);
        self.avoid_obstacles(&mut way, height);
        way.iter_mut().for_each(|p| *p += back);
        way
    }

    /// Leads a way on the plate that ends at `height` around what the toolhead must not run into.
    pub fn avoid_obstacles(&mut self, way: &mut Vec<Point>, height: i32) {
        let extruder = self.input.tools.tool(FilamentId(self.filament() as _)).index();
        // Also after custom G-code: where that seems to have left the nozzle is the best guess there is.
        if let Some(obstacles) = self.obstacles.get_mut(extruder).filter(|o| !o.is_empty()) {
            obstacles.avoid(way, self.nozzle.travel_heights(height));
        }
    }

    /// Runs the templates for a change of line type.
    fn change_role(&mut self, role: Role) -> Result<(), SliceError> {
        let last = self.last_role.replace(role);
        if last == Some(role) {
            return Ok(());
        }
        let templates = &self.input.config.templates;
        let of_filament = templates.filament_change_extrusion_role_gcode.at(self.filament());
        let sources = [
            ("change_extrusion_role_gcode", &templates.change_extrusion_role_gcode),
            ("filament_change_extrusion_role_gcode", &of_filament),
            ("process_change_extrusion_role_gcode", &templates.process_change_extrusion_role_gcode),
        ];
        for (name, source) in sources.into_iter().filter(|(_, source)| !source.is_empty()) {
            let event = RoleChange {
                layer_num: self.layer + 1,
                layer_z: self.layer_z,
                extrusion_role: role_name(Some(role)).into(),
                last_extrusion_role: role_name(last).into(),
            };
            self.custom(name, source, &event)?;
        }
        Ok(())
    }

    /// Prints a path. `speed` in mm/s replaces that of the settings. `supported` says that no part hangs over.
    // Orca: GCode.cpp::GCode::_extrude_piece
    pub fn path(
        &mut self,
        path: PathRef<'_>,
        speed: Option<f64>,
        supported: bool,
        site: &Site<'_>,
    ) -> Result<(), SliceError> {
        let Some(&first) = path.points().first() else { return Ok(()) };
        let (style, scarf, role) = (path.style(), path.is_scarf(), path.role());
        let mut pace = site.settings.pace(&style, scarf, speed);
        let share = site.share.map_or(1.0, |[from, to]| to - from);
        pace.flow_ratio *= f64::from(share);

        let layer_z = self.nozzle.layer_z();
        let start_z = path.lifts().map(|l| layer_z + mm_to_units(f64::from(l[0].z * share)));
        let first = first + site.shift;
        let climbs = start_z.is_some_and(|z| self.nozzle.would_move_to(z));
        if self.nozzle.position() != Some(first) || self.nozzle.has_to_rise() || climbs {
            self.travel(first, role, start_z, site);
        }
        if self.nozzle.z() != start_z.unwrap_or(layer_z) {
            self.nozzle.go_to_z(start_z.unwrap_or(layer_z));
        }
        self.write_labels();
        self.nozzle.unretract();
        self.nozzle.set_dynamics(pace.acceleration, pace.jerk, false);
        self.change_role(role)?;
        if role != Role::GapFill {
            self.last_main_role = Some(role);
        }

        let mut flags = LineFlags::NONE;
        if site.settings.eases_short(role) {
            flags = flags.with(LineFlags::EASE_SHORT);
        }
        if site.settings.always_cooled(role) {
            flags = flags.with(LineFlags::OVERHANG_FAN);
        }
        self.last_place = site.object.map(|(object, _)| (object.context.id, site.shift));
        let line = Line { feature: role.into(), width: style.width, height: style.height * share, flags };
        let slowdown = if supported { None } else { site.settings.slowdown(&style, scarf, &pace) };
        let underlay = site.object.and_then(|(_, around)| around.underlay.as_ref());
        let knots = underlay.zip(slowdown).and_then(|(u, s)| u.knots(path.points(), &s));
        self.lines(path, line, &pace, knots.as_deref(), site)
    }

    fn lines(
        &mut self,
        path: PathRef<'_>,
        line: Line,
        pace: &Pace,
        knots: Option<&[Knot]>,
        site: &Site<'_>,
    ) -> Result<(), SliceError> {
        let layer_z = self.nozzle.layer_z();
        let share = site.share.map_or(1.0, |[from, to]| f64::from(to - from));
        let filament = self.filament();
        let motion = self.nozzle.motion();
        let (area, max_flow) = (motion.cross_section, motion.max_flow);
        let varies = path.widths().is_some();
        let (points, nominal) = (path.points(), f64::from(path.style().flow));
        let mut knots = knots.unwrap_or_default().iter().peekable();
        let mut index = 0;
        let mut speed = pace.speed;
        let mut cooled = false;
        let mut started = false;
        // The speed at which the filament still melts in time, for each line if their widths differ.
        let limit = |flow: f64| if flow > 0.0 { max_flow / flow } else { f64::INFINITY };
        let limits: Vec<f64> = match varies && max_flow > 0.0 {
            true => path.lines().map(|l| limit(l.flow * pace.flow_ratio)).collect(),
            false => Vec::new(),
        };
        for (i, l) in path.lines().enumerate() {
            // Lines without length are left out of `lines`.
            while points[index] == points[index + 1] {
                index += 1;
            }
            let flow = l.flow * pace.flow_ratio;
            let mut line = line;
            if varies && (l.width - self.nozzle.state().line.width).abs() > SAME_WIDTH {
                line.width = l.width;
            } else if varies && self.nozzle.state().line.feature == line.feature {
                line.width = self.nozzle.state().line.width;
            }
            let length = l.segment.length();
            let mut at = 0.0;
            while at < 1.0 {
                if let Some(knot) = knots.next_if(|k| (k.line, k.at) <= (index, at)) {
                    // Small changes are left out, but the way back to the speed of the path is not.
                    if (knot.speed - speed).abs() > SAME_SPEED {
                        speed = knot.speed;
                    } else if (knot.speed - pace.speed).abs() <= SAME_SPEED {
                        speed = pace.speed;
                    }
                    cooled = knot.cooled;
                    continue;
                }
                let next = knots.peek().filter(|k| k.line == index && k.at < 1.0);
                let to = next.map_or(1.0, |k| k.at);
                let end = next.map_or(l.segment.b, |k| k.point) + site.shift;
                if cooled {
                    line.flags = line.flags.with(LineFlags::OVERHANG_FAN);
                }
                self.nozzle.line(line);
                let now = f64::from(self.nozzle.state().feedrate) / 60.0;
                let wanted = limits.get(i).map_or(speed, |limit| speed.min(*limit));
                if !started || !varies || !(-ROUNDING..=SAME_SPEED).contains(&(wanted - now)) {
                    let next = limits.get(i + 1..).unwrap_or_default().iter().map(|limit| speed.min(*limit));
                    self.nozzle.feedrate(60.0 * common_speed(wanted, next));
                    started = true;
                }
                let z = f64::from(l.z[0]) + f64::from(l.z[1] - l.z[0]) * to;
                let z = layer_z + mm_to_units(z * share);
                if l.flow == 0.0 || nominal == 0.0 {
                    self.nozzle.move_dry(end, z);
                } else {
                    let volume = flow * units_to_mm(length * (to - at));
                    self.nozzle.extrude(end, z, volume / area);
                    self.extruded[filament] += volume;
                    if self.picture.is_some() {
                        self.take_picture_here()?;
                    }
                }
                at = to;
            }
            index += 1;
        }
        Ok(())
    }

    /// Marks that something else than lines was printed, as after a prime tower.
    pub fn forget_role(&mut self) {
        self.last_role = None;
        self.last_place = None;
    }
}

/// The lowest speed of a line and those after it, up to the first that needs a speed of its own.
fn common_speed(first: f64, next: impl Iterator<Item = f64>) -> f64 {
    let (mut lowest, mut highest) = (first, first);
    for speed in next {
        let (low, high) = (lowest.min(speed), highest.max(speed));
        if high - low > SAME_SPEED {
            break;
        }
        (lowest, highest) = (low, high);
    }
    lowest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_share_the_speed_of_the_slowest() {
        assert_eq!(common_speed(50.0, [50.4, 49.6, 49.9, 48.0].into_iter()), 49.6);
        assert_eq!(common_speed(50.0, [48.9].into_iter()), 50.0, "it gets its own");
        assert_eq!(common_speed(50.0, [51.5, 49.5].into_iter()), 50.0);
        assert_eq!(common_speed(50.0, std::iter::empty()), 50.0);
    }
}
