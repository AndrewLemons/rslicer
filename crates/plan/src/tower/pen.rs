//! Writes moves on the tower.

use rslicer_gcode::{Cmd, Feature, Line, LineFlags, MoveKind, Op};
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{ArcFit, Point, Polygon, Rotation, Vector, fit_arcs, units_to_mm};

use super::Script;
use super::settings::{Filament, section};

/// Greatest distance of an arc from the points it stands for, in units.
const ARC_TOLERANCE: f64 = 1000.0;
/// Going back over what was just printed, in mm.
const WIPE_BACK: f64 = 5.0;

/// From tower coordinates to the plate.
#[derive(Clone, Copy, Debug)]
pub(super) struct Placement {
    pub rotation: Rotation,
    /// mm
    pub position: DVec2,
    /// mm, added before rotating.
    pub offset: DVec2,
}

impl Placement {
    pub fn apply(&self, p: DVec2) -> Point {
        Point::from_mm(self.rotation.apply(p + self.offset) + self.position)
    }

    pub fn polygon(&self, polygon: &Polygon) -> Polygon {
        polygon.iter().map(|p| self.apply(p.to_mm())).collect()
    }
}

/// Mirrors a box, so that every corner gets its turn as the start.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Flip {
    /// The sum of the ends of the box in X and in Y, if it is mirrored there.
    pub x: Option<f64>,
    pub y: Option<f64>,
}

impl Flip {
    /// Its own inverse.
    pub fn apply(self, p: DVec2) -> DVec2 {
        DVec2::new(self.x.map_or(p.x, |s| s - p.x), self.y.map_or(p.y, |s| s - p.y))
    }
}

/// How lines come out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stroke {
    /// mm
    pub width: f64,
    /// Height that the flow is meant for.
    pub height: f64,
    /// Factor on the flow.
    pub flow: f64,
}

/// Puts down lines, given in mm in tower coordinates.
///
/// The filament is ready at the start and at the end of each script, unless it was unloaded.
// Orca: WipeTower.cpp::WipeTowerWriter, WipeTower2.cpp::WipeTowerWriter2
pub(super) struct Pen<'a> {
    placement: Placement,
    filament: &'a Filament,
    pub flip: Flip,
    pub stroke: Stroke,
    arcs: bool,
    /// Before flipping back.
    at: DVec2,
    started: bool,
    script: Script,
    feedrate: f64,
    line: Option<Line>,
    /// mm³ since the start.
    pub volume: f64,
    travel_speed: f64,
}

impl<'a> Pen<'a> {
    pub fn new(
        placement: Placement,
        filament: &'a Filament,
        stroke: Stroke,
        travel_speed: f64,
        arcs: bool,
    ) -> Self {
        Self {
            placement,
            filament,
            flip: Flip::default(),
            stroke,
            arcs,
            at: DVec2::ZERO,
            started: false,
            script: Script::default(),
            feedrate: 0.0,
            line: None,
            volume: 0.0,
            travel_speed,
        }
    }

    /// The script, or `None` if nothing was drawn.
    pub fn finish(mut self) -> Option<Script> {
        self.script.ops.shrink_to_fit();
        (!self.script.ops.is_empty()).then_some(self.script)
    }

    pub fn filament(&self) -> &'a Filament {
        self.filament
    }

    /// Where the pen is, as the flipped box sees it.
    pub fn at(&self) -> DVec2 {
        self.flip.apply(self.at)
    }

    pub fn is_started(&self) -> bool {
        self.started
    }

    pub fn push(&mut self, cmd: Cmd) {
        self.script.ops.push(Op::from(cmd));
    }

    pub fn text(&mut self, text: &str) {
        let start = self.script.text.len() as u32;
        self.script.text.push_str(text);
        self.script.text.push('\n');
        self.push(Cmd::Raw { start, len: text.len() as u32 + 1, effects: 0 });
    }

    /// `speed` in mm/s.
    fn speed(&mut self, speed: f64) {
        if (speed - self.feedrate).abs() > 1e-6 {
            self.feedrate = speed;
            self.push(Cmd::Feedrate((60.0 * speed) as f32));
        }
    }

    pub fn describe(&mut self, stroke: Stroke) {
        let line = Line {
            feature: Feature::PrimeTower,
            width: stroke.width as f32,
            height: stroke.height as f32,
            flags: LineFlags::NONE,
        };
        if self.line != Some(line) {
            self.line = Some(line);
            self.push(Cmd::Line(line));
        }
    }

    /// Goes to a point that the first move of the script starts from, or by a travel if there was one before.
    pub fn go(&mut self, to: DVec2) {
        self.go_at(to, self.travel_speed);
    }

    pub fn go_at(&mut self, to: DVec2, speed: f64) {
        let to = self.flip.apply(to);
        if !self.started {
            self.started = true;
            self.script.start = self.placement.apply(to);
        } else if to.distance(self.at) > 1e-5 {
            self.speed(speed);
            self.push(Cmd::Move { kind: MoveKind::Travel, to: self.placement.apply(to), dz: 0, e: 0.0 });
        }
        self.at = to;
        self.leave_at_end();
    }

    /// Without filament in the way, by pulling it back first.
    pub fn hop(&mut self, to: DVec2) {
        let distance = self.flip.apply(to).distance(self.at);
        if self.started && distance > 2.0 {
            self.pull(self.filament.retraction);
            self.go(to);
            self.unpull(self.filament.retraction, 0.0);
        } else {
            self.go(to);
        }
    }

    fn leave_at_end(&mut self) {
        self.script.wipe.clear();
        self.script.wipe.push(self.placement.apply(self.at));
    }

    /// Filament in mm for each mm³.
    fn per_mm3(&self) -> f64 {
        1.0 / self.filament.area
    }

    fn mm3_per_mm(&self) -> f64 {
        section(self.stroke.width, self.stroke.height) * self.stroke.flow
    }

    /// Prints a line, no faster than the filament melts.
    pub fn draw(&mut self, to: DVec2, speed: f64) {
        let fastest = self.filament.max_flow / self.mm3_per_mm().max(1e-9);
        self.push_out(to, speed.min(fastest));
    }

    /// Prints a line at a speed that need not be good for printing.
    pub fn push_out(&mut self, to: DVec2, speed: f64) {
        debug_assert!(self.started);
        let to = self.flip.apply(to);
        let length = to.distance(self.at);
        if length < 1e-5 {
            return;
        }
        let flow = self.mm3_per_mm();
        self.describe(self.stroke);
        self.speed(speed);
        self.volume += flow * length;
        let e = flow * length * self.per_mm3();
        self.push(Cmd::Move { kind: MoveKind::Extrude, to: self.placement.apply(to), dz: 0, e: e as f32 });
        let from = self.placement.apply(self.at);
        self.at = to;
        self.leave_at_end();
        let back = (WIPE_BACK / length).min(1.0);
        let end = self.placement.apply(to);
        self.script.wipe.push(end + Vector::from_f64((from.as_f64() - end.as_f64()) * back));
    }

    /// Prints along points in mm, the first of which is where the pen is, with arcs if they fit.
    pub fn follow(&mut self, points: &[DVec2], speed: f64) {
        if !self.arcs || points.len() < 4 {
            for &p in points.iter().skip(1) {
                self.draw(p, speed);
            }
            return;
        }
        let placed: Vec<Point> = points.iter().map(|&p| self.placement.apply(self.flip.apply(p))).collect();
        let runs = fit_arcs(rslicer_geometry::Path::new(&placed), ArcFit::new(ARC_TOLERANCE));
        let flow = self.mm3_per_mm();
        for run in runs {
            let Some(arc) = run.arc else {
                for &p in &points[run.first + 1..=run.last] {
                    self.draw(p, speed);
                }
                continue;
            };
            let length = units_to_mm(arc.length());
            self.describe(self.stroke);
            self.speed(speed.min(self.filament.max_flow / flow.max(1e-9)));
            self.volume += flow * length;
            self.push(Cmd::Arc { center: arc.center, ccw: arc.sweep > 0.0 });
            self.push(Cmd::Move {
                kind: MoveKind::Extrude,
                to: placed[run.last],
                dz: 0,
                e: (flow * length * self.per_mm3()) as f32,
            });
            self.at = self.flip.apply(points[run.last]);
            self.leave_at_end();
        }
    }

    /// Moves `e` mm of filament on the way to a point, or in place. This is no line, whatever is pushed out.
    pub fn feed(&mut self, to: DVec2, e: f64, speed: f64) {
        let to = self.flip.apply(to);
        if to.distance(self.at) < 1e-5 {
            return self.filament_by(e, speed);
        }
        self.speed(speed);
        self.push(Cmd::Move { kind: MoveKind::Extrude, to: self.placement.apply(to), dz: 0, e: e as f32 });
        self.at = to;
        self.leave_at_end();
    }

    /// Moves filament with the nozzle at rest. `speed` is in mm/s of filament.
    pub fn filament_by(&mut self, e: f64, speed: f64) {
        if e.abs() > 1e-6 {
            self.speed(speed);
            self.push(Cmd::Filament { e: e as f32 });
        }
    }

    pub fn pull(&mut self, length: f64) {
        self.filament_by(-length, self.filament.retract_speed);
    }

    pub fn unpull(&mut self, length: f64, extra: f64) {
        self.filament_by(length + extra, self.filament.unretract_speed);
    }
}
