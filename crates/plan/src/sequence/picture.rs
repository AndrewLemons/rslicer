//! When the camera of a printer takes the picture of a layer.
//!
//! There are three ways. Where the bed moves, or with several nozzles, the picture is taken between lines, so that the
//! nozzle can wipe afterwards. Other printers take it before the first line. And some that look down on the bed do it
//! in the middle of a line, while the nozzle is as far from the camera as it gets.

use std::collections::VecDeque;
use std::fmt::Write;
use std::ops::Range;

use rslicer_config::enums::{LiftType, PrinterStructure, TimelapseMode};
use rslicer_gcode::emit;
use rslicer_gcode::variables::TimeLapse;
use rslicer_geometry::{Point, UNITS_PER_MM};
use rslicer_print::{FilamentId, Role, SliceError};

use super::layers::Printer;
use super::schedule::{PrintLayer, toolpaths};
use super::surroundings::Prepared;
use super::writer::Writer;
use crate::travel::Purpose;

/// How close to the farthest point the nozzle has to get, in mm.
const NEAR: f64 = 0.5;
/// Firmware can tell this many objects apart.
const MAX_OBJECTS: usize = 64;

/// A picture that is taken in the middle of a line.
pub(super) struct Picture {
    /// On the plate.
    at: Point,
    /// The nozzle that the camera follows.
    tool: usize,
    event: TimeLapse,
}

/// When the picture is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Moment {
    Never,
    BeforeLayer,
    /// See [`Picture`].
    InLine,
    BetweenLines,
}

impl Printer<'_> {
    /// Whether pictures are taken where the nozzle is farthest from the camera.
    fn looks_for_farthest(&self) -> bool {
        let output = &self.input.config.output;
        output.farthest_point_timelapse
            && output.timelapse_type == TimelapseMode::Traditional
            && output.printer_structure != PrinterStructure::I3
    }

    // Orca: GCode.cpp::GCode::process_layer
    pub(super) fn takes_picture_between_lines(&self) -> bool {
        let print = &self.input.config;
        let wants = self.bambu || !print.templates.time_lapse_gcode.is_empty();
        let moves_bed = print.output.printer_structure == PrinterStructure::I3 && !print.spiral.spiral_mode;
        wants && (moves_bed || self.input.tools.nozzles().len() > 1)
    }

    /// Finds out when to take the picture of a layer, and prepares one within a line. Other printers than Bambu Lab's
    /// have the G-code for it with that for the change of layer.
    pub(super) fn plan_picture(&mut self, layer: &PrintLayer<'_>, prepared: &Prepared) -> Moment {
        self.writer.picture = None;
        if self.looks_for_farthest()
            && let Some((at, tool)) = self.farthest(layer, prepared)
            && (tool == self.most_used_tool || self.input.tools.nozzles().len() == 1)
        {
            let mut event = self.picture_event(layer.tools.z);
            event.timelapse_inline_photo = true;
            self.writer.picture = Some(Picture { at, tool: self.most_used_tool, event });
            return Moment::InLine;
        }
        match (self.takes_picture_between_lines(), self.bambu) {
            (true, _) => Moment::BetweenLines,
            (false, true) => Moment::BeforeLayer,
            (false, false) => Moment::Never,
        }
    }

    /// The point of the outer walls that is farthest from the corner of the plate, or else of infill and support, and
    /// the nozzle that prints it.
    // Orca: GCode.cpp::GCode::compute_farthest_point
    fn farthest(&self, layer: &PrintLayer<'_>, prepared: &Prepared) -> Option<(Point, usize)> {
        let mut best: Option<((bool, i64), Point, usize)> = None;
        for (visit, filament) in layer.tools.filaments().enumerate() {
            let tool = self.input.tools.tool(filament).index();
            for (i, part) in layer.tools.parts.iter().enumerate() {
                let object = &self.input.objects[part.object as usize];
                for (copy, at) in object.copies.iter().enumerate() {
                    if layer.only.is_some_and(|only| only != (part.object as usize, copy)) {
                        continue;
                    }
                    let load = prepared.load(visit, i, copy);
                    let islands = load.islands.iter().flat_map(|l| l.walls.iter().chain(&l.fills));
                    for unit in islands.chain(&load.support) {
                        let Some(lines) = toolpaths(object, part, unit.source) else { continue };
                        for group in unit.groups.clone().map(|g| lines.group_at(g)) {
                            for path in group.chains().flat_map(|c| c.paths()) {
                                let is_wall = match path.role() {
                                    Role::OuterWall => true,
                                    Role::SparseInfill | Role::SolidInfill | Role::TopSurface => false,
                                    role if role.is_support() => false,
                                    _ => continue,
                                };
                                for p in path.points() {
                                    let p = *p + at.shift;
                                    let distance = i64::from(p.x).pow(2) + i64::from(p.y).pow(2);
                                    if best.is_none_or(|(known, ..)| (is_wall, distance) > known) {
                                        best = Some(((is_wall, distance), p, tool));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        best.map(|(_, p, tool)| (p, tool))
    }

    // Orca: GCode.cpp::GCode::timelapse_gcode_config
    pub(super) fn picture_event(&self, z: f64) -> TimeLapse {
        let tool = self.input.tools.tool(FilamentId::from_index(self.writer.filament())).index();
        TimeLapse {
            layer_num: self.writer.layer,
            layer_z: z,
            max_layer_z: self.writer.max_layer_z,
            most_used_physical_extruder_id: self.physical(self.most_used_tool),
            curr_physical_extruder_id: self.physical(tool),
            farthest_point_timelapse_enabled: self.looks_for_farthest(),
            ..TimeLapse::default()
        }
    }

    /// Pulls the filament back, lifts the nozzle and lets the camera take its picture.
    // Orca: GCode.cpp::GCode::generate_timelapse_gcode
    pub(super) fn take_picture(
        &mut self,
        layer: &PrintLayer<'_>,
        prepared: &Prepared,
    ) -> Result<(), SliceError> {
        self.writer.picture = None;
        let motion = self.writer.nozzle.motion();
        if motion.retract_at_layer_change {
            let kind = match motion.lift_kind {
                LiftType::Normal => LiftType::Normal,
                _ => LiftType::Spiral,
            };
            let settings = self.settings_of(Some(layer));
            self.writer.retract(&settings, Purpose::Travel, kind, true, None);
        }
        self.writer.write_labels();
        let event = self.picture_event(layer.tools.z);
        let around = self.objects_of(layer, prepared);
        self.writer.picture_gcode(&event, around.as_ref())?;
        self.writer.nozzle.lose_position();
        Ok(())
    }

    /// Commands around a picture that name the objects on the layer. If all of them are skipped, so is the picture.
    fn objects_of(&self, layer: &PrintLayer<'_>, prepared: &Prepared) -> Option<(String, String)> {
        let count: usize = self.input.objects.iter().map(|o| o.copies.len()).sum();
        if !self.bambu || !(2..=MAX_OBJECTS).contains(&count) {
            return None;
        }
        let here = self.numbers_of(layer, prepared, 0..layer.tools.visits.len());
        if here.is_empty() {
            return None;
        }
        let list = here.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        let set = self.set_of(&here);
        let number = self.writer.layer + 1;
        let (mut start, mut end) = (String::new(), String::new());
        let _ = writeln!(start, "; object ids of layer {number} start: {list}\nM624 {set}");
        let _ = writeln!(end, "; object ids of this layer{number} end: {list}\nM625");
        Some((start, end))
    }

    /// The objects that a visit prints, for `M624`: the filament for it is not needed if all of them are skipped.
    // Orca: GCode.cpp::GCode::process_layer
    pub(super) fn objects_to_flush_for(
        &self,
        layer: &PrintLayer<'_>,
        prepared: &Prepared,
        visit: usize,
    ) -> Option<String> {
        if !self.names_flushes() {
            return None;
        }
        let mut here = self.numbers_of(layer, prepared, visit..visit + 1);
        if visit + 1 == layer.tools.visits.len() {
            here.extend(&self.ahead);
        }
        (!here.is_empty()).then(|| self.set_of(&here))
    }

    /// The objects that the last filament of a layer goes on to print on those after it, until the next change. Without
    /// the change they would get the wrong filament. The reference leaves them out.
    pub(super) fn numbers_ahead(
        &self,
        layer: &PrintLayer<'_>,
        after: &[PrintLayer<'_>],
        prepared: &VecDeque<Prepared>,
    ) -> Vec<u32> {
        let (true, Some(last)) = (self.names_flushes(), layer.tools.visits.last()) else { return vec![] };
        let all: usize = self.input.objects.iter().map(|o| o.copies.len()).sum();
        let mut out = vec![];
        for (i, next) in after.iter().enumerate() {
            let visits = &next.tools.visits;
            if visits.first().is_some_and(|v| v.filament != last.filament) || out.len() == all {
                break;
            }
            // Further on, it is enough to know what could be there.
            out.extend(match prepared.get(i) {
                Some(prepared) => self.numbers_of(next, prepared, 0..1),
                None => self.numbers_where(next, |_, _| true),
            });
            out.sort_unstable();
            out.dedup();
            if visits.len() > 1 {
                break;
            }
        }
        out
    }

    /// Whether the printer can leave out changes of filament for objects that are skipped.
    pub(super) fn names_flushes(&self) -> bool {
        let count: usize = self.input.objects.iter().map(|o| o.copies.len()).sum();
        self.bambu && self.input.config.flush.support_object_skip_flush && count <= MAX_OBJECTS
    }

    /// The numbers of the copies that some visits print, in order.
    fn numbers_of(&self, layer: &PrintLayer<'_>, prepared: &Prepared, visits: Range<usize>) -> Vec<u32> {
        self.numbers_where(layer, |i, copy| visits.clone().any(|v| !prepared.load(v, i, copy).is_empty()))
    }

    /// The numbers of the copies on a layer that `is_wanted`, given the index of the part and the copy.
    fn numbers_where(&self, layer: &PrintLayer<'_>, is_wanted: impl Fn(usize, usize) -> bool) -> Vec<u32> {
        let mut here = vec![];
        for (i, part) in layer.tools.parts.iter().enumerate() {
            let object = part.object as usize;
            for (copy, at) in self.input.objects[object].copies.iter().enumerate() {
                let is_here = layer.only.is_none_or(|only| only == (object, copy));
                if is_here && is_wanted(i, copy) {
                    here.push(at.label.number);
                }
            }
        }
        here.sort_unstable();
        here
    }

    pub(super) fn set_of(&self, numbers: &[u32]) -> String {
        let mut all: Vec<u32> =
            self.input.objects.iter().flat_map(|o| o.copies.iter().map(|c| c.label.number)).collect();
        all.sort_unstable();
        emit::object_set(numbers.iter().filter_map(|n| all.binary_search(n).ok()))
    }
}

impl Writer<'_> {
    fn picture_gcode(
        &mut self,
        event: &TimeLapse,
        around: Option<&(String, String)>,
    ) -> Result<(), SliceError> {
        let source = &self.input.config.templates.time_lapse_gcode;
        let text = self.render("time_lapse_gcode", source, event)?;
        if let Some((start, _)) = around {
            self.nozzle.layer_mut().push_text(start.trim_end());
        }
        self.nozzle.custom(&text);
        if let Some((_, end)) = around {
            self.nozzle.layer_mut().push_text(end.trim_end());
        }
        Ok(())
    }

    /// Takes the picture that waits for the nozzle to get where it is now.
    // Orca: GCode.cpp::GCode::_extrude
    pub(super) fn take_picture_here(&mut self) -> Result<(), SliceError> {
        let filament = FilamentId::from_index(self.filament());
        let at = self.nozzle.last_position();
        let is_here = |p: &Picture| {
            p.at.distance(at) < NEAR * UNITS_PER_MM && p.tool == self.input.tools.tool(filament).index()
        };
        match self.picture.take_if(|p| is_here(p)) {
            // It goes with the object that is being printed. Marks of its own would end that for the printer.
            Some(Picture { event, .. }) => self.picture_gcode(&event, None),
            None => Ok(()),
        }
    }
}
