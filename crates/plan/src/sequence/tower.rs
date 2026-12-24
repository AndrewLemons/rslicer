//! Visits to the prime tower.
//!
//! The [`tower`](crate::tower) comes with all moves that are printed on it. What is between them happens here: getting
//! there and leaving again, and the change of the filament.

use rslicer_config::enums::{GcodeFlavor, LiftType, WipeTowerType};
use rslicer_gcode::variables::{ChangeFilament, Place};
use rslicer_gcode::{Cmd, Mark};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{MM_PER_UNIT, Point, Vector, mm_to_units};
use rslicer_print::{FilamentId, Role, SliceError};

use super::layers::Printer;
use super::schedule::PrintLayer;
use super::speeds::Settings;
use crate::tools::Change;
use crate::tower::{Script, Step, Stop, Tower};
use crate::travel::Purpose;

/// How far beside the tower nozzles wait, and how far its surroundings are left alone while they wipe there, in mm.
const WAIT_GAP: f64 = 2.0;
const WIPE_GAP: f64 = 3.0;

/// What there is to do at the tower.
#[derive(Clone, Copy)]
pub(super) struct Turn<'t> {
    pub tower: &'t Tower,
    pub stop: &'t Stop,
    /// Height of the tower in mm, without the offset of the printer.
    pub z: f64,
}

impl<'t> Turn<'t> {
    pub fn new(tower: Option<&'t Tower>, layer: &PrintLayer<'t>, visit: usize) -> Option<Self> {
        let (tower, layer) = (tower?, layer.tower?);
        Some(Self { tower, stop: layer.stops.get(visit)?.as_ref()?, z: layer.z })
    }
}

impl Printer<'_> {
    fn units_of(&self, z: f64) -> i32 {
        mm_to_units(z + self.input.config.first_layer.z_offset)
    }

    /// Prints what a filament has to at the tower, and changes to it if it is not in use yet.
    // Orca: GCode.cpp::WipeTowerIntegration::append_tcr, append_tcr2
    pub fn visit_tower(
        &mut self,
        filament: FilamentId,
        change: Option<&Change>,
        turn: Turn<'_>,
        layer: &PrintLayer<'_>,
    ) -> Result<(), SliceError> {
        let (stop, z) = (turn.stop, self.units_of(turn.z));
        let is_change = self.writer.nozzle.filament() != Some(filament.index());
        // The tower is made for speeds that the user must not change at the printer. Few firmwares can restore those.
        let flavor = self.input.config.output.gcode_flavor;
        let has_backup = is_change && matches!(flavor, GcodeFlavor::MarlinLegacy | GcodeFlavor::Marlin2);
        if has_backup {
            self.writer.nozzle.layer_mut().push_text("M220 B\nM220 S100");
        }
        if is_change {
            if let Some(before) = &stop.before {
                self.go_to_tower(before.start, z, turn, Some(layer), true);
                self.print_script(before, Some(layer));
            } else if let Some(at) = stop.change_at {
                self.go_to_tower(at, z, turn, Some(layer), true);
            }
            // The change can lead anywhere, so not at the height of a tower that is lower than the print.
            self.leave_tower(stop.before.as_ref().filter(|_| !stop.swaps), Some(layer), !stop.swaps);
            self.change_filament(filament, change, layer.tools.z, Some(layer), Some(turn))?;
            if let Some(wait) = stop.wait {
                self.go_to_tower(wait.at, self.writer.nozzle.layer_z(), turn, Some(layer), !stop.swaps);
                self.set_temperature(filament, wait.celsius, true);
            }
        }
        if let Some(after) = &stop.after {
            self.go_to_tower(after.start, z, turn, Some(layer), !(is_change && stop.swaps));
            self.print_script(after, Some(layer));
            self.leave_tower(Some(after), Some(layer), true);
        }
        if has_backup {
            self.writer.nozzle.layer_mut().push_text("M220 R");
        }
        Ok(())
    }

    /// Loads all filaments once and wipes them at the edge of the bed. `height` is that of the first layer in mm.
    // Orca: GCode.cpp::WipeTowerIntegration::prime
    pub fn prime(&mut self, tower: &Tower, height: f64) -> Result<(), SliceError> {
        let z = self.units_of(height);
        self.writer.nozzle.enter_layer(z, true);
        for (filament, stop) in &tower.priming {
            let turn = Turn { tower, stop, z: height };
            self.change_filament(*filament, None, height, None, Some(turn))?;
            if let Some(script) = &stop.after {
                self.go_to_tower(script.start, z, turn, None, false);
                self.print_script(script, None);
            }
        }
        Ok(())
    }

    /// Pulls the last filament out of the hotend, if that is up to us. Returns whether it is out.
    // Orca: GCode.cpp::WipeTowerIntegration::finalize
    pub fn unload_at_tower(&mut self) -> bool {
        let Some((tower, unload)) = self.input.tower.as_deref().and_then(|t| Some((t, t.unload.as_ref()?)))
        else {
            return false;
        };
        let z = self.units_of(unload.z).max(self.writer.nozzle.layer_z());
        if z > self.writer.nozzle.layer_z() {
            self.writer.nozzle.enter_layer(z, false);
        }
        let stop = Stop { swaps: true, ..Stop::default() };
        self.go_to_tower(unload.script.start, z, Turn { tower, stop: &stop, z: unload.z }, None, true);
        self.print_script(&unload.script, None);
        self.writer.forget_role();
        true
    }

    /// Goes to a point of the tower or beside it. The nozzle stays at the height of the layer on its way and only goes
    /// down at the end.
    fn go_to_tower(
        &mut self,
        to: Point,
        z: i32,
        turn: Turn<'_>,
        layer: Option<&PrintLayer<'_>>,
        retracts: bool,
    ) {
        let settings = self.settings_of(layer);
        let kind = self.lift_at_tower();
        if retracts {
            self.writer.retract(&settings, Purpose::Travel, kind, false, None);
        } else {
            self.writer.lift(kind);
        }
        let (acceleration, jerk) = settings.travel_dynamics(Role::PrimeTower, false);
        self.writer.nozzle.set_dynamics(acceleration, jerk, true);
        let from = self.writer.nozzle.last_position();
        let mut way = vec![from];
        way.extend(turn.tower.shape.way_in(from, to, &self.shared_area));
        way.push(to);
        let height = self.writer.nozzle.layer_z();
        self.writer.avoid_obstacles(&mut way, height);
        self.writer.write_labels();
        self.writer.nozzle.travel(&way[1..], None);
        self.writer.nozzle.go_to_z(z);
    }

    /// Gets ready to leave the tower: `script` was printed last. Goes up if the print is higher than the tower.
    fn leave_tower(&mut self, script: Option<&Script>, layer: Option<&PrintLayer<'_>>, retracts: bool) {
        self.writer.forget_role();
        let top = self.writer.nozzle.layer_z();
        let is_low = self.writer.nozzle.z() < top - rslicer_geometry::EPSILON;
        self.writer.nozzle.set_wipe(script.iter().flat_map(|s| s.wipe.iter().copied()));
        if is_low {
            if retracts {
                let settings = self.settings_of(layer);
                self.writer.retract(&settings, Purpose::Travel, self.lift_at_tower(), false, None);
            }
            self.writer.nozzle.go_to_z(top);
        }
    }

    fn lift_at_tower(&self) -> LiftType {
        match self.writer.nozzle.motion().lift_kind {
            LiftType::Auto => LiftType::Spiral,
            kind => kind,
        }
    }

    fn print_script(&mut self, script: &Script, layer: Option<&PrintLayer<'_>>) {
        let settings: Settings<'_> = self.settings_of(layer);
        let role = Role::PrimeTower;
        let filament = self.writer.filament();
        self.writer.nozzle.unretract();
        self.writer.nozzle.set_dynamics(settings.acceleration(role), settings.jerk(role), false);
        let nozzle = &mut self.writer.nozzle;
        nozzle.push(Cmd::Mark(Mark::TowerStart));
        let mut length = 0.0;
        for step in script.steps() {
            match step {
                Step::Cmd(cmd) => {
                    if let Cmd::Move { e, .. } | Cmd::Filament { e } = cmd {
                        length += f64::from(e);
                    }
                    nozzle.push(cmd);
                }
                Step::Text(text) => nozzle.layer_mut().push_text(text),
            }
        }
        nozzle.push(Cmd::Mark(Mark::TowerEnd));
        self.writer.extruded[filament] += length.max(0.0) * self.writer.nozzle.motion().cross_section;
    }

    /// Whether filaments are flushed elsewhere, so that the tower only gets nozzles ready.
    pub fn primes_only(&self) -> bool {
        self.bambu || self.input.config.tower.wipe_tower_type == WipeTowerType::Type1
    }

    /// Tells the template for a change what is special about one at the tower.
    pub fn describe_turn(&self, turn: Turn<'_>, old: Option<FilamentId>, event: &mut ChangeFilament) {
        let print = &*self.input.config;
        let (stop, shape) = (turn.stop, &turn.tower.shape);
        event.toolchange_z = turn.z;
        event.is_prime_tower_interface = stop.is_interface;
        if stop.is_interface {
            event.new_filament_temp = event.filament_tower_interface_print_temp;
        }
        if !self.primes_only() {
            return;
        }
        let new = FilamentId::from_index(event.next_extruder.max(0) as usize);
        let is_same_extruder =
            old.is_some_and(|old| self.input.tools.tool(old) == self.input.tools.tool(new));
        let stays_close = stop.before.is_some() && is_same_extruder && self.has_other_nozzle(old, new);
        event.wipe_avoid_perimeter = print.tower.prime_tower_skip_points && !stays_close;
        let bounds = shape.footprint.bounds();
        let (min, max) = (bounds.min.to_mm(), bounds.max.to_mm());
        // Orca: GCode.cpp::get_wipe_avoid_pos_x
        let sides = [max.x + WIPE_GAP, min.x - WIPE_GAP];
        if let Some(x) = sides.into_iter().find(|x| (100.0..250.0).contains(x)) {
            event.wipe_avoid_pos_x = x;
        }
        if self.writer.layer > 0 && !stop.is_interface {
            let cooling = &print.filament_change.filament_cooling_before_tower;
            event.filament_cooling_before_tower =
                (0..self.input.tools.filament_count()).map(|f| cooling.at(f)).collect();
        }
        let Some(after) = &stop.after else { return };
        let start = after.start.to_mm();
        event.after_toolchange = [start.x, start.y, f64::from(self.writer.nozzle.z()) * MM_PER_UNIT];
        event.wipe_tower_wait = Some(self.beside_tower(start, start.x < bounds.center().to_mm().x));
    }

    /// A place for the nozzle to heat up beside the tower.
    fn beside_tower(&self, at: DVec2, is_left: bool) -> Place {
        let x = at.x + if is_left { -WAIT_GAP } else { WAIT_GAP };
        let area = self.shared_area.bounds();
        let x = if area.has_area() { x.clamp(area.min.to_mm().x, area.max.to_mm().x) } else { x };
        Place(Some(DVec2::new(x, at.y)))
    }
}

/// Where nozzles can wait before the first change: on the side of the tower that faces the middle of the bed.
// Orca: GCode.cpp::GCode::_do_export
pub(super) fn wait_place(tower: &Tower, bed: &rslicer_geometry::Polygon) -> Place {
    let (tower, bed) = (tower.shape.footprint.bounds(), bed.bounds());
    let gap = Vector::new(i64::from(mm_to_units(WAIT_GAP)), 0);
    let center = tower.center();
    let mut at = if center.x < bed.center().x {
        Point::new(tower.max.x, center.y) + gap
    } else {
        Point::new(tower.min.x, center.y) - gap
    };
    if bed.has_area() {
        at.x = at.x.clamp(bed.min.x, bed.max.x);
    }
    Place(Some(at.to_mm()))
}
