//! What a printer can reach.

use rslicer_config::exclusions::{ExcludedVolume, Exclusions};
use rslicer_config::{Lookup, keys};
use rslicer_geometry::glam::{DAffine3, DVec2, DVec3};
use rslicer_geometry::{Aabb, AreaOps, MultiPolygon, Point, Polygon};
use rslicer_mesh::{Monitor, project};

use crate::{Object, Part};

/// The space in which a printer can place plastic, in the coordinates of a plate.
#[derive(Clone, Debug)]
pub struct BuildVolume {
    pub outline: Outline,
    /// Zero for no limit.
    pub height: f64,
    /// Where nothing may be printed, for any nozzle.
    pub excluded: Vec<ExcludedVolume>,
    /// What each nozzle can reach, on printers where that differs; otherwise empty.
    pub nozzles: Vec<(Outline, f64)>,
}

/// The shape of a bed or a part of it.
#[derive(Clone, Debug, PartialEq)]
pub enum Outline {
    Rectangle(Aabb<DVec2>),
    Circle {
        center: DVec2,
        radius: f64,
    },
    /// Any other outline, counter-clockwise.
    Custom(Vec<DVec2>),
}

/// Where a copy of an object is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Placement {
    /// It can be printed.
    Inside,
    /// It can be printed by some of the nozzles only: the bits that are set.
    Limited(u32),
    /// It reaches into an area that has to stay free.
    Blocked,
    /// It is partly on the bed.
    Crossing,
    /// It is on no part of the bed.
    Outside,
    /// It is below the bed entirely.
    Below,
}

/// Slack for objects that exactly fill the bed.
// Orca: BuildVolume.hpp::BuildVolume::SceneEpsilon, BedEpsilon
const SLACK: f64 = 1e-4;

impl Outline {
    /// Recognizes rectangles and circles among the points of a printer profile.
    // Orca: BuildVolume.cpp::BuildVolume::BuildVolume
    pub fn new(points: &[DVec2]) -> Self {
        let polygon: Polygon = points.iter().map(|p| Point::from_mm(*p)).collect();
        let bounds: Aabb<DVec2> = points.iter().copied().collect();
        let (size, area) = (bounds.size(), polygon.area().abs() / area_unit());
        if size.x > 0.0 && size.y > 0.0 && (area - size.x * size.y).abs() < 1e-3 * size.x.max(size.y) {
            return Self::Rectangle(bounds);
        }
        // The bounds of the corners of a regular polygon are not centered, so the circle is fitted.
        if points.len() > 7
            && let Some((center, radius)) = fit_circle(points)
        {
            let next = points.iter().cycle().skip(1);
            let is_round = points.iter().all(|p| (p.distance(center) - radius).abs() < 0.01)
                && points.iter().zip(next).all(|(a, b)| radius - ((*a + *b) * 0.5).distance(center) < 3.0);
            if is_round {
                return Self::Circle { center, radius };
            }
        }
        let mut points = points.to_vec();
        if !polygon.is_ccw() {
            points.reverse();
        }
        Self::Custom(points)
    }

    pub fn bounds(&self) -> Aabb<DVec2> {
        match self {
            Self::Rectangle(bounds) => *bounds,
            Self::Circle { center, radius } => Aabb::new(*center - *radius, *center + *radius),
            Self::Custom(points) => points.iter().copied().collect(),
        }
    }

    /// The outline as points, with circles in small steps.
    pub fn points(&self) -> Vec<DVec2> {
        match self {
            Self::Rectangle(b) => {
                vec![b.min, DVec2::new(b.max.x, b.min.y), b.max, DVec2::new(b.min.x, b.max.y)]
            }
            Self::Circle { center, radius } => {
                let corner = |i: u32| *center + DVec2::from_angle(f64::from(i).to_radians()) * *radius;
                (0..360).map(corner).collect()
            }
            Self::Custom(points) => points.clone(),
        }
    }

    pub fn contains(&self, p: DVec2) -> bool {
        match self {
            Self::Rectangle(b) => b.inflated(SLACK).contains(p),
            Self::Circle { center, radius } => p.distance(*center) <= radius + SLACK,
            Self::Custom(points) => polygon(points).offset(units(SLACK)).contains(Point::from_mm(p)),
        }
    }

    /// Whether everything in `area`, whose convex hull is `hull`, is within the outline.
    fn holds(&self, hull: &[DVec2], area: impl FnOnce() -> MultiPolygon) -> bool {
        match self {
            // For convex shapes the corners decide.
            Self::Rectangle(_) | Self::Circle { .. } => hull.iter().all(|p| self.contains(*p)),
            Self::Custom(points) => {
                let allowed = polygon(points).offset(units(SLACK));
                let is_within = |area: &MultiPolygon| area.difference(&allowed).is_empty();
                is_within(&polygon(hull).merged()) || is_within(&area())
            }
        }
    }

    fn touches(&self, hull: &[DVec2], area: impl FnOnce() -> MultiPolygon) -> bool {
        let bed = polygon(&self.points());
        bed.overlaps(&polygon(hull)) && bed.overlaps(&area())
    }
}

fn units(mm: f64) -> f64 {
    mm * rslicer_geometry::UNITS_PER_MM
}

fn area_unit() -> f64 {
    units(1.0) * units(1.0)
}

fn polygon(points: &[DVec2]) -> Polygon {
    points.iter().map(|p| Point::from_mm(*p)).collect()
}

/// The circle with the least squared algebraic distance to the points.
fn fit_circle(points: &[DVec2]) -> Option<(DVec2, f64)> {
    let count = points.len() as f64;
    let mean = points.iter().sum::<DVec2>() / count;
    let (mut xx, mut xy, mut yy, mut rhs) = (0.0, 0.0, 0.0, DVec2::ZERO);
    for p in points.iter().map(|p| *p - mean) {
        (xx, xy, yy) = (xx + p.x * p.x, xy + p.x * p.y, yy + p.y * p.y);
        rhs += p * p.length_squared() * 0.5;
    }
    let determinant = xx * yy - xy * xy;
    if determinant.abs() < 1e-9 * (xx + yy).powi(2) {
        return None;
    }
    let offset = DVec2::new(rhs.x * yy - rhs.y * xy, rhs.y * xx - rhs.x * xy) / determinant;
    let center = mean + offset;
    let radius = (points.iter().map(|p| p.distance_squared(center)).sum::<f64>() / count).sqrt();
    Some((center, radius))
}

/// The outline from above of the printed parts of an object that lie above the plate.
pub(crate) struct Footprint<'a> {
    object: &'a Object,
    by: &'a DAffine3,
    pub hull: Vec<DVec2>,
    pub bounds: Aabb<DVec3>,
}

impl<'a> Footprint<'a> {
    pub fn new(object: &'a Object, by: &'a DAffine3) -> Self {
        let mut bounds = Aabb::EMPTY;
        let mut points = Vec::new();
        for part in solids(object) {
            let to_plate = *by * part.transform;
            let hull = part.mesh.hull();
            // What is below the plate is not printed.
            for point in hull.points_above(&to_plate, 0.0) {
                bounds = bounds.including(point);
                points.push(point.truncate());
            }
        }
        // Points as floating-point numbers, since objects can be far outside of the range of integer coordinates.
        Self { object, by, hull: hull_of(points), bounds }
    }

    /// The exact outline, which is much slower than the hull.
    pub fn silhouette(&self) -> MultiPolygon {
        let mut area = MultiPolygon::default();
        for part in solids(self.object) {
            if let Ok([up, down]) = project(&part.mesh, &(*self.by * part.transform), Monitor::NONE) {
                area = area.union(&(up, down));
            }
        }
        area.intersection(&polygon(&self.hull))
    }

    fn is_in_reach(&self) -> bool {
        // Integer coordinates end at 21 m.
        const FAR: f64 = 10_000.0;
        self.hull.iter().all(|p| p.abs().max_element() < FAR)
    }
}

fn solids(object: &Object) -> impl Iterator<Item = &Part> {
    // Flat parts have no hull and print nothing.
    object.solids().map(|p| &**p).filter(|p| !p.mesh.hull().is_empty())
}

/// Convex hull by Andrew's monotone chain.
fn hull_of(mut points: Vec<DVec2>) -> Vec<DVec2> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let mut hull: Vec<DVec2> = Vec::with_capacity(points.len());
    for pass in 0..2 {
        let start = hull.len();
        for &p in &points {
            while hull.len() >= start + 2 {
                let (a, b) = (hull[hull.len() - 2], hull[hull.len() - 1]);
                if (b - a).perp_dot(p - b) > 0.0 {
                    break;
                }
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
        if pass == 0 {
            points.reverse();
        }
    }
    hull
}

impl BuildVolume {
    /// Reads the build volume of a printer.
    // Orca: Plater.cpp::Plater::priv::set_bed_shape
    pub fn of(printer: &impl Lookup) -> Self {
        let outline = Outline::new(&printer.get_or_default(keys::BED_PRINTABLE_AREA));
        let height = printer.get_or_default(keys::BED_PRINTABLE_HEIGHT).max(0.0);
        let areas = printer.get(keys::EXTRUDER_PRINTABLE_AREA).unwrap_or_default();
        let heights = printer.get(keys::EXTRUDER_PRINTABLE_HEIGHT).unwrap_or_default();
        let excluded = Exclusions::of(printer).all();
        let areas: Vec<_> = areas.iter().map(|points| &**points).collect();
        Self::new(outline, height).with_nozzles(&areas, &heights).with_excluded(excluded)
    }

    pub fn new(outline: Outline, height: f64) -> Self {
        Self { outline, height, excluded: Vec::new(), nozzles: Vec::new() }
    }

    pub fn with_excluded(self, excluded: Vec<ExcludedVolume>) -> Self {
        Self { excluded, ..self }
    }

    /// Limits what each nozzle can reach. Nozzles without a height of their own reach as high as the bed allows.
    pub fn with_nozzles(mut self, areas: &[&[DVec2]], heights: &[f64]) -> Self {
        let nozzle = |(index, area): (usize, &&[DVec2])| {
            (Outline::new(area), heights.get(index).copied().filter(|h| *h > 0.0).unwrap_or(self.height))
        };
        let nozzles: Vec<_> = areas.iter().enumerate().map(nozzle).collect();
        let is_special =
            |(outline, height): &(Outline, f64)| *outline != self.outline || *height != self.height;
        if nozzles.iter().any(is_special) {
            self.nozzles = nozzles;
        }
        self
    }

    /// Width and depth of the bed.
    pub fn size(&self) -> DVec2 {
        self.outline.bounds().size()
    }

    /// The box around the build volume. Without a limit of the height it is as high as wide.
    pub fn bounds(&self) -> Aabb<DVec3> {
        let bed = self.outline.bounds();
        let height = if self.height > 0.0 { self.height } else { bed.size().max_element() };
        Aabb { min: bed.min.extend(0.0), max: bed.max.extend(height) }
    }

    /// Checks where an object is with this transform, which is relative to the plate.
    // Orca: BuildVolume.cpp::BuildVolume::object_state, Plater.cpp::Plater::priv::update_print_volume_state
    pub fn place(&self, object: &Object, transform: &DAffine3) -> Placement {
        let is_empty = solids(object).next().is_none();
        if is_empty {
            return Placement::Inside;
        }
        let footprint = Footprint::new(object, transform);
        if footprint.bounds.is_empty() || footprint.bounds.max.z <= SLACK {
            return Placement::Below;
        }
        if !footprint.is_in_reach() {
            return Placement::Outside;
        }
        let silhouette = std::cell::OnceCell::new();
        let area = || silhouette.get_or_init(|| footprint.silhouette()).clone();
        let fits = |outline: &Outline, height: f64| {
            let is_low = height <= 0.0 || footprint.bounds.max.z <= height + SLACK;
            is_low && outline.holds(&footprint.hull, area)
        };
        if !fits(&self.outline, self.height) {
            let is_touching = self.outline.touches(&footprint.hull, area);
            return if is_touching { Placement::Crossing } else { Placement::Outside };
        }
        let is_blocked = |volume: &ExcludedVolume| {
            let (low, high) = (footprint.bounds.min.z, footprint.bounds.max.z);
            let outline = polygon(&volume.outline);
            low < volume.z_max
                && high > volume.z_min
                && outline.overlaps(&polygon(&footprint.hull))
                && outline.overlaps(&area())
        };
        if self.excluded.iter().any(is_blocked) {
            return Placement::Blocked;
        }
        let reached = self.nozzles.iter().enumerate().filter(|(_, (outline, height))| fits(outline, *height));
        let mask = reached.fold(0, |mask, (nozzle, _)| mask | 1u32 << nozzle.min(31));
        match self.nozzles.len() {
            count if mask.count_ones() as usize == count => Placement::Inside,
            _ if mask == 0 => Placement::Crossing,
            _ => Placement::Limited(mask),
        }
    }
}

impl Placement {
    pub fn is_printable(self) -> bool {
        matches!(self, Self::Inside | Self::Limited(_))
    }
}

/// The convex outline of an object from above, in the coordinates of its plate.
pub(crate) fn hull_from_above(object: &Object, by: &DAffine3) -> (Polygon, Aabb<DVec3>) {
    let footprint = Footprint::new(object, by);
    let hull = if footprint.is_in_reach() { polygon(&footprint.hull) } else { Polygon::default() };
    (hull, footprint.bounds)
}
