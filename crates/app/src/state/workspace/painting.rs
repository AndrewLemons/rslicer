//! Painting supports, seams, colours and fuzzy skin onto parts.

use std::collections::HashMap;

use rslicer_mesh::{self as mesh, Mesh, Paint, Painter, Plane, State, Stroke};
use rslicer_model::{Painting, Part, Shared};

use super::*;

/// What paint decides.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Medium {
    Supports,
    Seam,
    Color,
    Fuzzy,
}

impl Medium {
    pub const ALL: [Self; 4] = [Self::Supports, Self::Seam, Self::Color, Self::Fuzzy];

    pub fn label(self) -> &'static str {
        match self {
            Self::Supports => "Paint supports",
            Self::Seam => "Paint seam",
            Self::Color => "Paint colour",
            Self::Fuzzy => "Paint fuzzy skin",
        }
    }

    pub fn command(self) -> Command {
        match self {
            Self::Supports => Command::PaintSupports,
            Self::Seam => Command::PaintSeam,
            Self::Color => Command::PaintColor,
            Self::Fuzzy => Command::PaintFuzzy,
        }
    }

    pub fn of(self, painting: &Painting) -> &Shared<Paint> {
        match self {
            Self::Supports => &painting.supports,
            Self::Seam => &painting.seam,
            Self::Color => &painting.color,
            Self::Fuzzy => &painting.fuzzy,
        }
    }

    fn of_mut(self, painting: &mut Painting) -> &mut Shared<Paint> {
        match self {
            Self::Supports => &mut painting.supports,
            Self::Seam => &mut painting.seam,
            Self::Color => &mut painting.color,
            Self::Fuzzy => &mut painting.fuzzy,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tip {
    /// What a disc covers as seen from the eye.
    Round,
    /// The surface inside a ball, whichever way it faces.
    Ball,
    /// The surface up to sharp edges.
    Fill,
    /// All between two heights.
    Band,
}

/// The brush in hand. One for all kinds of paint, so that its size need not be set again.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Brush {
    pub tip: Tip,
    /// mm.
    pub radius: f64,
    /// Height of a band, mm.
    pub height: f64,
    /// Sharpest edge that filling crosses, in degrees. 0 paints single triangles.
    pub angle: f64,
    /// Leaves alone what needs no support.
    pub only_overhangs: bool,
    states: [State; 4],
}

impl Brush {
    pub const RADIUS: std::ops::RangeInclusive<f64> = 0.2..=50.0;

    /// What it paints with.
    pub fn state(&self, medium: Medium) -> State {
        self.states[medium as usize]
    }

    pub fn load(&mut self, medium: Medium, state: State) {
        self.states[medium as usize] = state;
    }
}

impl Default for Brush {
    fn default() -> Self {
        // Painting with the first filament would seldom change a thing.
        Self {
            tip: Tip::Round,
            radius: 2.5,
            height: 1.0,
            angle: 30.0,
            only_overhangs: false,
            states: [1, 1, 2, 1],
        }
    }
}

/// Where the brush is on a part, in the viewport's world.
#[derive(Clone, Copy, Debug)]
pub struct Touch {
    pub part: PartId,
    pub copy: InstanceId,
    pub triangle: u32,
    pub at: DVec3,
}

/// How the user looks at the scene.
#[derive(Clone, Copy, Debug)]
pub struct Sight {
    pub eye: DVec3,
    /// What is above it is cut away.
    pub section: Option<Plane>,
}

/// A part being painted.
pub struct Canvas {
    painter: Painter,
    /// The paint of the document that the painter started from or that it became.
    synced: u64,
    mesh: u64,
    /// Counts changes.
    pub revision: u64,
    is_wet: bool,
    smooth: Option<Smooth>,
}

/// A connected surface without sharp edges, kept for when the pointer moves on it.
struct Smooth {
    start: u32,
    angle: f64,
    clip: Option<Plane>,
    /// In ascending order.
    triangles: Arc<Vec<u32>>,
}

/// What a click with the fill tip paints.
#[derive(Clone)]
pub enum Area {
    Triangles(Arc<Mesh>, Arc<Vec<u32>>),
    /// Part of a triangle, by its number in there.
    Piece(u32, u32, [Vec3; 3]),
}

impl Area {
    /// Of its triangles, in the coordinates of the part.
    pub fn corners(&self) -> Vec<Vec3> {
        match self {
            Self::Triangles(mesh, triangles) => {
                triangles.iter().flat_map(|t| mesh.corners(*t as usize)).collect()
            }
            Self::Piece(_, _, corners) => corners.to_vec(),
        }
    }
}

impl Canvas {
    pub fn painter(&self) -> &Painter {
        &self.painter
    }

    /// What to fill from a point on a triangle, up to edges sharper than an angle in degrees.
    fn area(&mut self, triangle: u32, at: DVec3, angle: f64, clip: Option<Plane>) -> Area {
        if angle <= 0.0 {
            let (piece, corners) = self.painter.piece_at(triangle, at);
            return Area::Piece(triangle, piece, corners);
        }
        let known = self.smooth.take().filter(|s| {
            // Every triangle of a surface leads to the same surface, but for the clipped one a fill may start from.
            let is_on = s.start == triangle || clip.is_none() && s.triangles.binary_search(&triangle).is_ok();
            is_on && s.angle == angle && s.clip == clip
        });
        let smooth = known.unwrap_or_else(|| {
            let triangles = Arc::new(self.painter.smooth_area(triangle, angle.to_radians(), clip));
            Smooth { start: triangle, angle, clip, triangles }
        });
        let area = Area::Triangles(self.painter.mesh().clone(), smooth.triangles.clone());
        self.smooth = Some(smooth);
        area
    }
}

/// Everything painting needs while its tool is in use.
#[derive(Default)]
pub struct Easel {
    pub brush: Brush,
    medium: Option<Medium>,
    canvases: HashMap<PartId, Canvas>,
}

impl Easel {
    pub fn canvas(&self, part: PartId) -> Option<&Canvas> {
        self.canvases.get(&part)
    }

    /// The canvas of a part with the document's paint on it.
    fn prepare(&mut self, medium: Medium, part: &Part) -> &mut Canvas {
        if self.medium != Some(medium) {
            self.canvases.clear();
            self.medium = Some(medium);
        }
        let paint = medium.of(&part.paint);
        let (mesh, version) = (part.mesh.version(), paint.version());
        let canvas = self.canvases.entry(part.id).or_insert_with(|| Canvas {
            painter: Painter::new(part.mesh.mesh().clone(), paint),
            synced: version,
            mesh,
            revision: 0,
            is_wet: false,
            smooth: None,
        });
        if canvas.mesh != mesh {
            canvas.smooth = None;
            canvas.painter = Painter::new(part.mesh.mesh().clone(), paint);
        } else if canvas.synced != version && !canvas.is_wet {
            canvas.painter.set(paint);
        } else {
            return canvas;
        }
        (canvas.mesh, canvas.synced) = (mesh, version);
        canvas.revision += 1;
        canvas
    }
}

fn plane_in(space: &DAffine3, plane: &Plane) -> Plane {
    let normal = space.matrix3.transpose() * plane.normal;
    Plane::through(space.inverse().transform_point3(plane.normal * plane.offset), normal)
}

impl Workspace {
    pub fn medium(&self) -> Option<Medium> {
        if let Tool::Paint(medium) = self.tool { Some(medium) } else { None }
    }

    /// Takes undo and other changes over into the painters, and puts them away when painting is over.
    pub(super) fn sync_easel(&mut self) {
        let Some(medium) = self.medium() else {
            self.easel.canvases.clear();
            return;
        };
        let document = &self.history.present().document;
        self.easel.canvases.retain(|id, _| document.part(*id).is_some());
        let open: Vec<PartId> = self.easel.canvases.keys().copied().collect();
        for (_, part) in open.into_iter().filter_map(|id| document.part(id)) {
            self.easel.prepare(medium, part);
        }
    }

    fn touched(&self, touch: &Touch) -> Option<(Arc<Part>, DAffine3)> {
        let (_, part) = self.document().part(touch.part)?;
        let (_, copy) = self.document().instance(touch.copy)?;
        Some((part.clone(), self.placement(copy) * part.transform))
    }

    /// Paints from one place to another. The last one says where the brush is now. Nothing is kept until
    /// [`Workspace::end_stroke`].
    pub fn stroke(&mut self, from: Option<&Touch>, to: &Touch, sight: &Sight, erase: bool) {
        let Some(medium) = self.medium() else { return };
        let Some((part, space)) = self.touched(to) else { return };
        let brush = self.easel.brush;
        let state = if erase { 0 } else { brush.state(medium) };
        let threshold = self.support_threshold();
        let canvas = self.easel.prepare(medium, &part);
        let home = space.inverse();
        let clip = sight.section.map(|plane| plane_in(&space, &plane));
        let from = from.filter(|from| from.part == to.part).map_or(to.at, |from| from.at);
        let (start, end) = (home.transform_point3(from), home.transform_point3(to.at));
        let tip = match brush.tip {
            Tip::Round => mesh::Brush::Disc {
                from: start,
                to: end,
                eye: home.transform_point3(sight.eye),
                radius: brush.radius,
            },
            Tip::Ball => mesh::Brush::Ball { from: start, to: end, radius: brush.radius },
            Tip::Band => {
                let [bottom, top] = brush_band(&brush, to.at.z);
                mesh::Brush::Heights { bottom, top }
            }
            Tip::Fill => {
                match canvas.area(to.triangle, end, brush.angle, clip) {
                    Area::Triangles(_, chosen) => {
                        canvas.painter.set_triangles(chosen.iter().copied(), state);
                    }
                    Area::Piece(triangle, piece, _) => canvas.painter.set_piece(triangle, piece, state),
                }
                (canvas.is_wet, canvas.revision) = (true, canvas.revision + 1);
                return;
            }
        };
        let overhangs = (medium == Medium::Supports && brush.only_overhangs && state != 0)
            .then_some(threshold.to_radians());
        let stroke = Stroke { overhangs, clip, ..Stroke::new(tip, space) };
        canvas.painter.stroke(to.triangle, &stroke, state);
        (canvas.is_wet, canvas.revision) = (true, canvas.revision + 1);
    }

    /// Puts the strokes since the last time into the document, as one step to undo.
    pub fn end_stroke(&mut self) {
        let Some(medium) = self.medium() else { return };
        let wet = self.easel.canvases.iter_mut().filter(|(_, canvas)| canvas.is_wet);
        let painted: Vec<(PartId, Paint)> = wet
            .map(|(id, canvas)| {
                canvas.is_wet = false;
                (*id, canvas.painter.paint())
            })
            .collect();
        self.repaint(medium.label(), medium, painted);
    }

    /// Replaces the paint of parts where it differs.
    fn repaint(&mut self, label: &str, medium: Medium, painted: Vec<(PartId, Paint)>) {
        let document = self.document();
        let differs = |(id, paint): &(PartId, Paint)| {
            document.part(*id).is_some_and(|(_, part)| **medium.of(&part.paint) != *paint)
        };
        let painted: Vec<_> = painted.into_iter().filter(differs).collect();
        if painted.is_empty() {
            return;
        }
        let versions = self.edit(label, None, |d| {
            let mut versions = Vec::new();
            for (id, paint) in painted {
                if let Some(part) = d.part_mut(id) {
                    let paint = Shared::new(paint);
                    versions.push((id, paint.version()));
                    *medium.of_mut(&mut part.paint) = paint;
                }
            }
            versions
        });
        // The painters made this paint, so they need not read it again.
        for (id, version) in versions {
            if let Some(canvas) = self.easel.canvases.get_mut(&id) {
                canvas.synced = version;
            }
        }
    }

    /// The parts that the paint tools' "Remove all" is about: those selected, or all on the plate.
    fn canvas_parts(&self) -> Vec<Arc<Part>> {
        let chosen = self.selected_objects();
        let all = self.document().objects.iter().filter(|object| {
            if chosen.is_empty() {
                object.instances.iter().any(|copy| copy.plate == Some(self.plate))
            } else {
                chosen.contains(&object.id)
            }
        });
        let parts = all.flat_map(|object| object.solids());
        parts.filter(|p| self.selection.part.is_none_or(|id| p.id == id)).cloned().collect()
    }

    pub fn is_painted(&self, medium: Medium) -> bool {
        self.canvas_parts().iter().any(|part| !medium.of(&part.paint).is_empty())
    }

    pub fn remove_paint(&mut self, medium: Medium) {
        let parts = self.canvas_parts().iter().map(|part| (part.id, Paint::default())).collect();
        self.repaint("Remove paint", medium, parts);
        self.sync_easel();
    }

    /// What a click with the fill tip would paint.
    pub fn would_fill(&mut self, touch: &Touch, sight: &Sight) -> Option<Area> {
        let medium = self.medium()?;
        let (part, space) = self.touched(touch)?;
        let angle = self.easel.brush.angle;
        let clip = sight.section.map(|plane| plane_in(&space, &plane));
        let at = space.inverse().transform_point3(touch.at);
        Some(self.easel.prepare(medium, &part).area(touch.triangle, at, angle, clip))
    }

    /// Surfaces tilted less than this from level need support, in degrees.
    pub fn support_threshold(&self) -> f64 {
        let angle = self.number(Scope::Print, 0, "support_threshold_angle");
        if angle > 0.0 { angle } else { 30.0 }
    }
}

/// The heights that the band covers around the pointer.
pub fn brush_band(brush: &Brush, z: f64) -> [f64; 2] {
    let bottom = (z - brush.height / 2.0).max(0.0);
    [bottom, bottom + brush.height]
}
