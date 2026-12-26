//! Where the prime tower stands, and what is in its way.

use std::sync::Arc;

use rslicer_config::keys;
use rslicer_config::mixed::MixedFilaments;
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{AreaOps, EPSILON_MM, Point, PointsExt, Polygon, UNITS_PER_MM, Vector, convex_hull};
use rslicer_model::BuildVolume;
use rslicer_plan::tools::{Request, ToolPlan};
use rslicer_plan::tower::{Expected, Obstacle, PlaceError, Shape, Tower, TowerError, estimate, shared_area};
use rslicer_print::{FilamentId, Severity};

use crate::plate::Plate;
use crate::print::Finished;
use crate::problem::{Problem, Reason};
use crate::snapshot::Snapshot;

/// More than half the width of any line on the tower, in mm: outlines are in the middle of lines.
const HALF_LINE: f64 = 0.5;
const MARGIN: f64 = 2.0;
/// Settings are written with three decimals in mm, which must not put the tower over the edge of the bed.
const ROUNDING: f64 = 1e-3;
/// What the tower that is printed may reach beyond the expected one, in mm: layers of another height take other widths.
const SPARE: f64 = 1.0;

impl Plate {
    /// The room that the prime tower takes at most, to show it before slicing and to keep objects away from it.
    pub fn expected_tower(&self) -> Result<Option<Shape>, TowerError> {
        let layers = || self.objects.iter().flat_map(|o| o.plan.layers());
        // A mixed filament takes turns between real ones.
        let mixed = MixedFilaments::of(&*self.config);
        let used = self.filaments.iter().map(|f| f.index());
        let mut filaments: Vec<FilamentId> = used
            .clone()
            .chain(mixed.expand(used))
            .filter(|f| !mixed.is_mixed(*f))
            .map(FilamentId::from_index)
            .collect();
        filaments.sort_unstable();
        filaments.dedup();
        let expected = Expected {
            filaments,
            height: layers().map(|l| l.print_z).fold(0.0, f64::max),
            layer_height: layers().map(|l| l.height).fold(f64::INFINITY, f64::min),
            maps_filaments: self.is_bambu,
        };
        estimate(&self.print, &expected)
    }

    /// Where nothing up to `top` mm may stand.
    fn excluded_areas(&self, top: f64) -> Vec<Polygon> {
        let polygon = |points: &[DVec2]| -> Polygon { points.iter().map(|p| Point::from_mm(*p)).collect() };
        let excluded = BuildVolume::of(&*self.config).excluded;
        excluded.iter().filter(|v| v.z_min < top).map(|v| polygon(&v.outline)).collect()
    }

    /// Whether a tower up to `top` mm stands where all nozzles can print.
    fn check_tower_place(&self, shape: &Shape, top: f64) -> Option<Reason> {
        shape.check(&shared_area(&self.print), &self.excluded_areas(top)).err().map(|error| match error {
            PlaceError::OffBed => Reason::TowerOffBed,
            PlaceError::Blocked => Reason::TowerInExcludedArea,
        })
    }

    /// What probably is wrong with the place of the tower. Only slicing tells for sure, because the tower may turn out
    /// smaller, and there may be room for it within the hull of an object.
    pub(crate) fn guess_tower_problems(&self) -> Vec<Problem> {
        let shape = match self.expected_tower() {
            Ok(Some(shape)) => shape,
            Ok(None) => return vec![],
            Err(error) => return vec![Problem::error(Reason::Tower(error))],
        };
        let warning = |reason| Problem { warning: Some(Severity::Critical), ..Problem::error(reason) };
        let mut out: Vec<Problem> =
            self.check_tower_place(&shape, shape.height).map(warning).into_iter().collect();
        for object in &self.objects {
            let (hull, _) = object.hull_from_above();
            let is_near = |copy: &Point| {
                let mut hull = hull.clone();
                hull.translate(copy.to_vector());
                hull.overlaps(&shape.footprint)
            };
            if object.copies.iter().any(is_near) {
                out.push(warning(Reason::TowerOverlap(Overlap::Object)).of_object(object.source));
            }
        }
        out
    }
}

/// Moves the prime tower to the closest place on the bed that is `gap` mm away from all objects, if it is outside of the
/// bed or in the way of an object. Returns its new position in mm if it was moved.
///
/// It stays where it is if there is no room at all: [`check`](crate::check) then says what is wrong.
// Orca: Print.cpp::nearest_clear_wipe_tower_anchor, PartPlate.cpp::PartPlateList::set_default_wipe_tower_pos_for_plate
pub fn make_room_for_tower(snapshot: &mut Snapshot, gap: f64) -> Option<DVec2> {
    let plate = Plate::new(snapshot).ok()?;
    if plate.guess_tower_problems().is_empty() {
        return None;
    }
    let shape = plate.expected_tower().ok()??;
    let mut taken: Vec<Polygon> = plate.excluded_areas(shape.height);
    for object in &plate.objects {
        let (hull, _) = object.hull_from_above();
        taken.extend(object.copies.iter().map(|copy| {
            let mut hull = hull.clone();
            hull.translate(copy.to_vector());
            hull
        }));
    }
    let area = shared_area(&plate.print);
    let find = |margin: f64| {
        let bed = area.offset(-margin * UNITS_PER_MM);
        let bed: Polygon = bed.points().iter().copied().collect();
        shape.shift_to_clear(&bed, &taken, gap)
    };
    let shift = find(SPARE).or_else(|| find(ROUNDING))?;
    let project = &plate.print.project;
    let to = DVec2::new(project.prime_tower_x.at(0), project.prime_tower_y.at(0)) + shift.to_mm();
    let to = (to * 1e3).round() / 1e3;
    let config = Arc::make_mut(&mut snapshot.config);
    config.set(keys::PROJECT_PRIME_TOWER_X, [to.x].into_iter().collect());
    config.set(keys::PROJECT_PRIME_TOWER_Y, [to.y].into_iter().collect());
    Some(to)
}

/// What the tower would be printed into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlap {
    Object,
    Support,
}

impl std::fmt::Display for Overlap {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::Object => "object",
            Self::Support => "support of the object",
        })
    }
}

/// Everything that is printed beside the tower.
fn obstacles(plate: &Plate, objects: &[Finished]) -> Vec<Obstacle> {
    let of = |(print, object): (&crate::PrintObject, &Finished)| {
        let (hull, bounds) = print.hull_from_above();
        let support = object.layers.support.as_deref().map_or(&[][..], Vec::as_slice);
        // Layers count from the bed, also on a raft.
        let layers = object.layers.plan.iter().flat_map(|p| p.layers().last()).map(|l| l.print_z);
        let top = layers.chain(support.iter().map(|l| l.print_z)).fold(bounds.max.z, f64::max);
        let points = support.iter().flat_map(|l| {
            let lines = l.toolpaths.bounds();
            let corners = lines.has_area().then(|| lines.corners());
            corners.into_iter().flatten().chain(l.islands.points().iter().copied())
        });
        let hull = convex_hull(hull.iter().copied().chain(points));
        let place = move |copy: &Point| {
            let mut hull = hull.clone();
            hull.translate(copy.to_vector());
            Obstacle { hull, top }
        };
        print.copies.iter().map(place).collect::<Vec<_>>()
    };
    plate.objects.iter().zip(objects).flat_map(of).collect()
}

/// Whether an object really gets in the way of a tower up to `top` mm.
fn overlap(object: &Finished, copy: Point, shape: &Shape, first: f64, top: f64) -> Option<Overlap> {
    let place = |polygon: &Polygon| {
        let mut polygon = polygon.clone();
        polygon.translate(Vector::ZERO - copy.to_vector());
        polygon
    };
    let brim = [place(&shape.footprint)];
    let body = place(&shape.outline).offset(HALF_LINE * UNITS_PER_MM);
    let hits = |z: f64, bottom: f64, islands: &rslicer_geometry::MultiPolygon| {
        // Layers of support may begin and end anywhere.
        bottom < top - EPSILON_MM
            && z > EPSILON_MM
            && if bottom < first - EPSILON_MM { brim.overlaps(islands) } else { body.overlaps(islands) }
    };
    let layers = &object.layers;
    if let (Some(plan), Some(islands)) = (&layers.plan, &layers.islands) {
        let mut all = plan.layers().iter().zip(islands.iter());
        if all.any(|(layer, (_, islands))| hits(layer.print_z, layer.print_z - layer.height, islands.areas()))
        {
            return Some(Overlap::Object);
        }
    }
    let mut support = layers.support.iter().flat_map(|s| s.iter());
    support.any(|l| hits(l.print_z, l.print_z - l.height, &l.islands)).then_some(Overlap::Support)
}

/// Makes the tower of a plan, if it needs one, and checks that it has room.
///
/// Returns notes for the user as well, or what keeps the plate from being printed.
pub(crate) fn make_tower(
    request: &Request,
    plan: &ToolPlan,
    plate: &Plate,
    objects: &[Finished],
) -> Result<(Option<Tower>, Vec<Problem>), Vec<Problem>> {
    let obstacles = obstacles(plate, objects);
    let tower = Tower::new(request, plan, &obstacles);
    let tower = tower.map_err(|error| vec![Problem::error(Reason::Tower(error))])?;
    let Some(tower) = tower else { return Ok((None, vec![])) };

    // While the tower is printed, everything beside it is no higher than the print is then.
    let printed = plan.passes[0].layers.iter().zip(&tower.layers).filter(|(_, tower)| tower.is_some());
    let mut heights = printed.map(|(layer, _)| layer.z);
    let first = heights.next().unwrap_or(0.0);
    let top = heights.next_back().unwrap_or(first);
    let shape = &tower.shape;
    let mut errors: Vec<Problem> =
        plate.check_tower_place(shape, top).map(Problem::error).into_iter().collect();
    // Lines and compensation reach a bit beyond the hull of a model.
    let reach = shape.footprint.offset(MARGIN * UNITS_PER_MM);
    let mut rest = &obstacles[..];
    for (print, object) in plate.objects.iter().zip(objects) {
        let own;
        (own, rest) = rest.split_at(print.copies.len());
        let near = print.copies.iter().zip(own).filter(|(_, own)| own.hull.overlaps(&reach));
        let mut found = near.filter_map(|(copy, _)| overlap(object, *copy, shape, first, top));
        if let Some(what) = found.next() {
            errors.push(Problem::error(Reason::TowerOverlap(what)).of_object(print.source));
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let mut notes = vec![];
    if tower.kept_sparse {
        let setting = keys::PRIME_TOWER_SKIP_SPARSE_LAYERS;
        notes.push(Problem::warning(Reason::TowerKeptWhole).with_setting(setting));
    }
    let primed = tower.primed_area();
    if primed.has_area() {
        let primed: Polygon = primed.corners().into_iter().collect();
        let is_hit = |hull: &Polygon| hull.overlaps(&primed);
        if is_hit(&shape.footprint) || obstacles.iter().any(|o| is_hit(&o.hull)) {
            notes.push(Problem::warning(Reason::PrimingOverlap));
        }
    }
    Ok((Some(tower), notes))
}
