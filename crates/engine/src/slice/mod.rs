//! The slice step: cuts objects into layers, divides these into regions and corrects their outlines.

mod compensate;
mod interlock;
mod overhang;
mod paint;
mod parts;
mod polyholes;
mod support_marks;

pub use support_marks::{SupportMarks, support_marks};

use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;
use rslicer_config::{RegionConfig, Step};
use rslicer_geometry::{AreaOps, MultiPolygon, Point, Rect, order_points};
use rslicer_mesh::{MeshError, Monitor};
use rslicer_print::{
    IslandLayer, Job, LayerId, Layered, ObjectContext, Painted, RegionAreas, SliceError, Warning,
};

use crate::plate::{Plate, PrintObject};
use crate::regions::painted_colors;

/// A layer at work: the areas of each region.
pub(crate) type Regions = Vec<MultiPolygon>;

/// What the slice step makes.
#[derive(Clone, Debug)]
pub struct Sliced {
    pub context: ObjectContext,
    pub islands: Layered<IslandLayer>,
    pub outlines: Layered<RegionAreas>,
}

/// A failure of the slice step.
fn failed(layer: Option<LayerId>, reason: impl ToString) -> SliceError {
    SliceError::Step { step: Step::Slice, layer, reason: reason.to_string() }
}

/// Bytes that a print needs at least for these areas: for what is kept of their walls, and for the search for seams, which
/// looks at all layers at once. Nobody may be refused by mistake, so lines within the walls, support, memory that is only
/// needed for a while and the finished G-code are left out. Usual prints take twice as much or more.
fn least_memory<'a>(layers: impl Iterator<Item = &'a MultiPolygon>) -> u64 {
    /// The point in the areas and in the wall, a candidate for the seam, and its place in the indices.
    const CORNER: usize = 100;
    /// The records of the wall, and its place in the indices.
    const OUTLINE: usize = 200;
    let rings = layers.flat_map(|areas| areas.iter()).flat_map(|area| area.rings());
    rings.map(|ring| (OUTLINE + CORNER * ring.len()) as u64).sum()
}

/// Slices an object. `foresee` is told how many bytes it is going to need at least, as soon as that is known.
// Orca: PrintObjectSlice.cpp::PrintObject::slice, slice_volumes
pub fn slice(
    job: &Job,
    plate: &Plate,
    object: &PrintObject,
    foresee: &(dyn Fn(u64) + Sync),
) -> Result<Sliced, SliceError> {
    let _span = tracing::debug_span!("slice", object = &*object.object.name).entered();
    let phases = Phases { job, done: AtomicUsize::new(0) };
    let mut context = ObjectContext {
        id: object.id,
        print: plate.print.clone(),
        config: object.config.clone(),
        regions: object.region_contexts(),
        tools: plate.tools.clone(),
        slicing: object.slicing,
        plan: object.plan.clone().into(),
        bounds: Rect::EMPTY,
    };

    let mut layers = parts::slice_regions(&phases, &context, object, foresee)?;
    while layers.last().is_some_and(|regions| regions.iter().all(MultiPolygon::is_empty)) {
        layers.pop();
    }
    if layers.is_empty() {
        return Err(failed(
            None,
            "nothing to print was found at any height. Check the size of the model, or repair it",
        ));
    }
    let mut plan = object.plan.clone();
    plan.truncate(layers.len());
    context.plan = plan.into();

    overhang::make_printable(job, &context, &mut layers)?;
    let slicing = &context.config.slicing;
    let has_growth = slicing.xy_contour_compensation != 0.0 || slicing.xy_hole_compensation != 0.0;
    let is_colored = !painted_colors(&object.object.parts, context.tools.filament_count()).is_empty();
    let layers = paint::apply_colors(&phases, &context, object, layers)?;
    let (layers, is_fuzzy) = paint::apply_fuzzy_skin(&phases, &context, object, layers)?;
    // Painting divides the outlines as they are in the model. Moving them afterwards would leave gaps.
    for (_, painted) in
        [(is_colored, Painted::Colors), (is_fuzzy, Painted::FuzzySkin)].iter().filter(|(is, _)| *is)
    {
        if has_growth {
            job.warn(Warning::CompensationIgnored { object: object.id, painted: *painted });
        }
    }
    let layers = interlock::generate(&phases, &context, layers)?;
    let compensated = compensate::compensate(&phases, &context, layers, is_colored || is_fuzzy)?;
    let (islands, outlines) = polyholes::convert(&phases, &context, compensated)?;

    foresee(least_memory(islands.iter()));
    context.bounds =
        islands.iter().flat_map(|layer| layer.iter()).map(|a| a.bounds()).fold(Rect::EMPTY, Rect::union);
    let islands = islands.into_par_iter().map(IslandLayer::new).collect::<Vec<_>>();
    let outlines = outlines
        .par_iter()
        .map(|regions| RegionAreas::from_regions(regions.iter().map(|r| r.iter())))
        .collect::<Vec<_>>();
    phases.job.progress(Step::Slice, 100, 100);
    Ok(Sliced { context, islands: islands.into(), outlines: outlines.into() })
}

/// Shares the progress of the step out among its parts.
pub(crate) struct Phases<'a> {
    pub job: &'a Job,
    /// The highest percentage reported.
    done: AtomicUsize,
}

impl<'a> Phases<'a> {
    /// For work that is part of another step.
    fn silent(job: &'a Job) -> Self {
        Self { job, done: AtomicUsize::new(usize::MAX) }
    }

    fn report(&self, percent: Range<usize>, part: f64) {
        let now = percent.start + (part * percent.len() as f64) as usize;
        if now > self.done.fetch_max(now, Ordering::Relaxed) {
            self.job.progress(Step::Slice, now, 100);
        }
    }

    /// Turns every layer into something else in parallel. The error is that of the lowest layer that fails.
    pub fn layers<T: Send, U: Send>(
        &self,
        percent: Range<usize>,
        layers: Vec<T>,
        change: impl Fn(LayerId, T) -> Result<U, SliceError> + Sync,
    ) -> Result<Vec<U>, SliceError> {
        let count = layers.len();
        let done = AtomicUsize::new(0);
        let results: Vec<Result<U, SliceError>> = layers
            .into_par_iter()
            .enumerate()
            .map(|(i, layer)| {
                self.job.check()?;
                let result = change(LayerId::from_index(i), layer);
                self.report(
                    percent.clone(),
                    (done.fetch_add(1, Ordering::Relaxed) + 1) as f64 / count as f64,
                );
                result
            })
            .collect();
        self.job.check()?;
        results.into_iter().collect()
    }

    /// Runs something that takes a mesh monitor.
    pub fn mesh<T>(
        &self,
        percent: Range<usize>,
        run: impl FnOnce(Monitor) -> Result<T, MeshError>,
    ) -> Result<T, SliceError> {
        let cancelled = || self.job.check().is_err();
        let progress = |part: f32| self.report(percent.clone(), part.into());
        match run(Monitor { cancelled: Some(&cancelled), progress: Some(&progress) }) {
            Err(MeshError::Cancelled) => Err(SliceError::Cancelled),
            other => other.map_err(|e| failed(None, e)),
        }
    }
}

/// The areas of all regions that print anything, grown by `gap` and merged.
// Orca: Layer.cpp::Layer::merged
fn merged(context: &ObjectContext, regions: &[MultiPolygon], gap: f64) -> MultiPolygon {
    // Regions without any settings that make lines are a way to cut holes.
    let prints = |config: &RegionConfig| {
        let shells = &config.shells;
        shells.bottom_shell_layers > 0
            || shells.top_shell_layers > 0
            || config.infill.sparse_infill_density.0 > 0.0
            || config.walls.wall_loops > 0
    };
    let areas = context.regions.iter().zip(regions).filter(|(r, _)| prints(&r.config));
    areas.map(|(_, a)| a.offset(gap)).collect::<Vec<_>>().merged()
}

/// Puts areas in an order that keeps travel short.
// Orca: Layer.cpp::Layer::make_slices
fn ordered(areas: &MultiPolygon) -> MultiPolygon {
    let starts: Vec<Point> = areas.iter().map(|a| a.contour()[0]).collect();
    order_points(&starts, None).into_iter().filter_map(|i| areas.get(i)).collect()
}

fn append(to: &mut MultiPolygon, from: MultiPolygon) {
    if to.is_empty() {
        *to = from;
    } else {
        to.extend(from.iter());
    }
}

/// Whether the bounds of two areas meet.
fn near(a: &MultiPolygon, b: &MultiPolygon) -> bool {
    a.bounds().intersects(b.bounds())
}
