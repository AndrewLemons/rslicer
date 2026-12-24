use rslicer_geometry::{MultiPolygon, Point, Vector};
use rslicer_print::{IslandLayer, LayerId, Layered, RegionAreas};

/// What the Support step reads, besides the job and the [`ObjectContext`](rslicer_print::ObjectContext).
///
/// All of it comes from the Slice step. Tops and bridges are found again from the outlines, which is cheap, so support
/// runs next to the walls and does not start over when walls, shells or infill change.
#[derive(Clone, Copy, Debug)]
pub struct SupportInput<'a> {
    pub islands: &'a Layered<IslandLayer>,
    pub outlines: &'a Layered<RegionAreas>,
    /// Areas to support in any case, from modifiers and painting, by layer. Empty if there are none.
    pub enforcers: &'a [MultiPolygon],
    /// Areas not to support, likewise.
    pub blockers: &'a [MultiPolygon],
    /// Points on painted vertical faces, which have no area on any layer, and the direction the faces look. Trees grow
    /// tips there.
    pub enforced_points: &'a [Vec<(Point, Vector)>],
    /// Where the printer can print, in the object's coordinates. Trees stay inside.
    pub bed: Option<&'a MultiPolygon>,
}

impl<'a> SupportInput<'a> {
    pub fn island(&self, layer: usize) -> &'a MultiPolygon {
        self.islands[LayerId::from_index(layer)].areas()
    }

    pub fn enforcer(&self, layer: usize) -> Option<&'a MultiPolygon> {
        self.enforcers.get(layer).filter(|a| !a.is_empty())
    }

    pub fn blocker(&self, layer: usize) -> Option<&'a MultiPolygon> {
        self.blockers.get(layer).filter(|a| !a.is_empty())
    }
}
