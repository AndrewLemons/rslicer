use rayon::prelude::*;
use rslicer_geometry::{AreaOps, EPSILON_MM, MultiPolygon, Point, Segment, SegmentTree, mm_to_units_f64};
use rslicer_print::SliceError;

use super::{RESOLUTION, Tree};

/// An area to find the way out of.
#[derive(Debug)]
pub struct Field {
    pub area: MultiPolygon,
    edges: SegmentTree,
}

impl From<MultiPolygon> for Field {
    fn from(area: MultiPolygon) -> Self {
        Self { edges: SegmentTree::from(&area), area }
    }
}

impl Field {
    pub fn contains(&self, p: Point) -> bool {
        self.edges.contains(p)
    }

    /// The nearest point on the outline.
    pub fn nearest(&self, p: Point) -> Option<Point> {
        self.edges.nearest(p).map(|n| n.point)
    }

    /// Whether any part of the line is inside.
    pub fn crosses(&self, a: Point, b: Point) -> bool {
        self.contains(a) || self.edges.intersects(Segment { a, b })
    }
}

/// Where the centers of branches of some radius cannot be.
#[derive(Debug)]
pub struct Obstacles {
    /// They would be too close to the object.
    pub collision: Field,
    /// They could not get around the object on the way to the bed.
    pub avoidance: Field,
}

/// Obstacles by radius and layer. Only what branches can meet is there.
#[derive(Debug)]
pub struct Avoidance {
    /// By radius step, then a list of layers that goes up.
    by_radius: Vec<Vec<(u32, Obstacles)>>,
    empty: Obstacles,
}

/// Radii are rounded up to one of these.
pub fn radius_step(radius: f64) -> usize {
    ((radius - EPSILON_MM) / RESOLUTION).ceil().max(0.0) as usize
}

impl Avoidance {
    pub fn get(&self, radius: f64, layer: usize) -> &Obstacles {
        let at = |layers: &Vec<(u32, Obstacles)>| layers.binary_search_by_key(&(layer as u32), |l| l.0).ok();
        let steps = self.by_radius.iter().skip(radius_step(radius));
        // The step itself is there, unless the radius was rounded another way.
        steps.filter_map(|layers| Some(&layers[at(layers)?].1)).next().unwrap_or(&self.empty)
    }
}

impl Tree<'_> {
    /// Works out the obstacles for the given radius steps and object layers.
    // Orca: TreeSupport.cpp::TreeSupportData::calculate_avoidance and calculate_collision
    pub fn avoidance(&self, mut needed: Vec<(usize, usize)>) -> Result<Avoidance, SliceError> {
        needed.par_sort_unstable();
        needed.dedup();
        let steps = needed.last().map_or(0, |n| n.0 + 1);
        let gap = self.params.gap_xy;
        let resolution = mm_to_units_f64(RESOLUTION);
        let layers = self.object.plan.layers();
        // Every layer depends on the one below, but radii do not depend on each other.
        let chain = |step: usize| -> Result<Vec<(u32, Obstacles)>, SliceError> {
            let wanted =
                &needed[needed.partition_point(|n| n.0 < step)..needed.partition_point(|n| n.0 <= step)];
            let Some(&(_, last)) = wanted.last() else { return Ok(Vec::new()) };
            let distance = mm_to_units_f64(step as f64 * RESOLUTION + gap);
            let mut out = Vec::with_capacity(wanted.len());
            let mut wanted = wanted.iter().map(|w| w.1).peekable();
            let mut avoidance = MultiPolygon::new();
            for layer in 0..=last {
                self.job.check()?;
                let collision = self.outlines[layer].offset(distance).simplify(resolution);
                avoidance = match layer.checked_sub(1) {
                    Some(below) if !avoidance.is_empty() => {
                        let shrunk = avoidance.offset(-mm_to_units_f64(layers[below].height * self.lean));
                        if shrunk.is_empty() { collision.clone() } else { shrunk.union(&collision) }
                    }
                    _ => collision.clone(),
                };
                if wanted.next_if_eq(&layer).is_some() {
                    let obstacles =
                        Obstacles { collision: collision.into(), avoidance: avoidance.clone().into() };
                    out.push((layer as u32, obstacles));
                }
            }
            Ok(out)
        };
        let by_radius = (0..steps).into_par_iter().map(chain).collect::<Result<_, _>>()?;
        Ok(Avoidance {
            by_radius,
            empty: Obstacles { collision: MultiPolygon::new().into(), avoidance: MultiPolygon::new().into() },
        })
    }

    /// Moves `from` away from `field` until it is `distance` mm off, by at most `reach` mm. `None` if that is not enough
    /// to get out.
    // Orca: TreeSupport.cpp::move_out_expolys
    pub fn move_out(field: &Field, from: Point, distance: f64, reach: f64) -> Option<Point> {
        let clear = Field::from(field.area.offset(mm_to_units_f64(distance)));
        if !clear.contains(from) {
            return Some(from);
        }
        let outside = clear.nearest(from)?;
        let way = outside - from;
        let limit = from + way.with_length(mm_to_units_f64(reach));
        let target = if way.length_mm() > reach { limit } else { outside };
        if !field.contains(from) {
            return Some(target);
        }
        (!field.contains(limit)).then_some(limit)
    }
}
