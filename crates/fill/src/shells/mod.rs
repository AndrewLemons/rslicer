//! Decides what each area of a layer becomes: tops, bottoms, bridges, solid shells or sparse infill.

use rslicer_geometry::Polyline;
use rslicer_print::{
    IslandLayer, Job, LayerId, Layered, ObjectContext, RegionAreas, RegionId, SliceError, Surfaces, WallAreas,
};

mod anchoring;
mod areas;
mod classify;
mod combine;
mod external;
mod horizontal;
mod over_infill;
mod vertical;

pub(crate) use areas::pack;
use areas::{LineTable, State};

/// The areas before bridges over infill, which depend on the infill below them.
pub(crate) struct Draft {
    lines: LineTable,
    exposed: State,
    fill: State,
    candidates: Layered<Vec<over_infill::Candidate>>,
}

impl Draft {
    // Orca: PrintObject.cpp::prepare_infill, up to bridge_over_infill
    pub fn new(
        job: &Job,
        object: &ObjectContext,
        islands: &Layered<IslandLayer>,
        outlines: &Layered<RegionAreas>,
        areas: &Layered<WallAreas>,
        rotation: f64,
    ) -> Result<Self, SliceError> {
        let lines = LineTable::new(object)?;
        let exposed = classify::classify(job, object, &lines, islands, outlines, areas)?;
        let mut fill = classify::clip_to_fill(job, object, &exposed, areas)?;
        vertical::vertical_shells(job, object, &lines, islands, areas, &exposed, &mut fill)?;
        horizontal::horizontal_shells(job, object, &lines, &exposed, &mut fill)?;
        let fill = external::expand_external(job, object, &lines, rotation, &fill)?;
        let candidates = over_infill::find_candidates(job, object, &lines, areas, &fill)?;
        Ok(Self { lines, exposed, fill, candidates })
    }

    /// The areas of a layer as infill generators should see them.
    pub fn areas_for_guides(&self, object: &ObjectContext, layer: LayerId) -> Surfaces {
        let extended = over_infill::extend_for_lightning(object, &self.fill, &self.candidates, layer);
        pack(extended.as_ref().unwrap_or(&self.fill[layer]), object.plan[layer].height)
    }

    /// Whether any bridge needs to know the infill below.
    pub fn has_bridges(&self) -> bool {
        self.candidates.iter().any(|(_, c)| !c.is_empty())
    }

    /// Builds the bridges over infill, and returns what is exposed and what to fill.
    pub fn finish(
        self,
        job: &Job,
        object: &ObjectContext,
        areas: &Layered<WallAreas>,
        rotation: f64,
        direction: &(dyn Fn(RegionId, LayerId) -> f64 + Sync),
        sparse_lines: &(dyn Fn(LayerId, &Surfaces) -> Result<Vec<Polyline>, SliceError> + Sync),
    ) -> Result<(Layered<Surfaces>, Layered<Surfaces>), SliceError> {
        let Self { lines, exposed, mut fill, candidates } = self;
        let pack = |state: &State| -> Layered<Surfaces> {
            state.iter().map(|(layer, regions)| pack(regions, object.plan[layer].height)).collect()
        };
        if candidates.iter().any(|(_, c)| !c.is_empty()) {
            let sparse =
                |layer: LayerId| sparse_lines(layer, &areas::pack(&fill[layer], object.plan[layer].height));
            let bridges =
                over_infill::stretch(job, object, areas, &fill, candidates, rotation, direction, &sparse)?;
            fill = over_infill::insert(job, object, &lines, &fill, &bridges)?;
        }
        let mut fill = over_infill::double(job, object, &lines, fill)?;
        combine::combine_infill(job, object, &lines, &mut fill)?;
        Ok((pack(&exposed), pack(&fill)))
    }
}
