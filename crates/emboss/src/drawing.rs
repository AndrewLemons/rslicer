use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{AreaOps, FillRule, MultiPolygon, Point, Rect, Workspace};

/// A flat shape to emboss: the outlines of a text or of an SVG file, in mm on our grid, with Y up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawing {
    /// Letters, or fills and strokes, from bottom to top. They may overlap.
    pub pieces: Vec<Piece>,
    /// The height at which each line of a text meets the model when its letters follow the surface one by one, in mm.
    pub lines: Vec<f64>,
}

/// A part of a [`Drawing`] that stays rigid when the pieces are placed one by one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Piece {
    pub area: MultiPolygon,
    /// The index into [`Drawing::lines`].
    pub line: u32,
}

impl Drawing {
    pub fn is_empty(&self) -> bool {
        self.pieces.iter().all(|p| p.area.is_empty())
    }

    pub fn bounds(&self) -> Rect {
        self.pieces.iter().map(|p| p.area.bounds()).fold(Rect::EMPTY, Rect::union)
    }

    /// Everything the pieces cover together.
    pub fn merged(&self) -> MultiPolygon {
        if let [only] = &self.pieces[..] {
            return only.area.clone();
        }
        let areas: Vec<&MultiPolygon> = self.pieces.iter().map(|p| &p.area).collect();
        areas.merged()
    }

    /// The drawing with every coordinate multiplied, for instance to give an SVG file another size. Negative factors
    /// mirror it.
    pub fn scaled(&self, x: f64, y: f64) -> Self {
        let mut workspace = Workspace::default();
        let scale = |piece: &Piece| {
            let mut area = piece.area.clone();
            for p in area.points_mut() {
                *p = Point::from_f64(p.as_f64() * DVec2::new(x, y));
            }
            // Rounding and mirroring leave outlines that are no longer clean.
            let mut clean = MultiPolygon::default();
            workspace.merge(&area, FillRule::NonZero, &mut clean);
            Piece { area: clean, line: piece.line }
        };
        Self {
            pieces: self.pieces.iter().map(scale).collect(),
            lines: self.lines.iter().map(|h| h * y).collect(),
        }
    }
}
