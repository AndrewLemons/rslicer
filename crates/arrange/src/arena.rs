//! One plate with everything that could go on it, prepared for packing.

use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::sync::{Arc, RwLock};

use rayon::prelude::*;
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{
    AreaOps, MultiPolygon, Point, PointsExt, Polygon, Rect, Rotation, UNITS_PER_MM, Vector, convex_hull,
    min_area_rect,
};
use rustc_hash::FxHashMap;

use crate::input::{Axis, Clearance, Item, KeepOut, Options, Plate, Pose, vector};
use crate::shape::{Bed, Convex, convex_pieces, cover, is_dented, no_fit};

/// Parts may come this much too close, in units, so that rounding does not keep out a part that fits exactly.
pub const SLACK: f64 = 50.0;
/// Parts whose shorter side is at least this fraction of the longer one, squared, have no long side to align.
// Orca: Arrange.cpp::update_selected_items_axis_align
const ROUNDISH: f64 = 0.66;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Part,
    Tower(Option<Clearance>),
}

/// Items that behave the same, and the shapes they can be placed as.
#[derive(Debug)]
pub struct Class {
    pub item: Item,
    pub kind: Kind,
    /// Nearest to the present rotation first. Empty when the item does not fit the plate.
    pub shapes: Vec<Shape>,
}

/// A class in one rotation.
#[derive(Debug)]
pub struct Shape {
    pub rotation: f64,
    pub bounds: Rect,
    /// Where the origin of the outline can be on the empty plate.
    pub room: MultiPolygon,
    hull: Polygon,
    pieces: Vec<Convex>,
    mirrored: Vec<Convex>,
    margin: f64,
    avoids_soft: bool,
}

/// A shape in a class, by index.
pub type ShapeId = (u32, u32);

#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub shape: ShapeId,
    pub offset: Vector,
    /// Index of the item, unused for fixed parts.
    pub item: usize,
}

pub struct Arena<'a> {
    pub options: &'a Options,
    pub classes: Vec<Class>,
    /// The class of every item, by index in the request. Items that are not to be placed have none.
    pub class_of: Vec<u32>,
    pub fixed: Vec<Placed>,
    pub tower: Option<u32>,
    pub tower_always: bool,
    /// Where the middle of all parts should be.
    pub target: DVec2,
    pub bounds: Rect,
    bed: Bed,
    keep_outs: Vec<(&'a KeepOut, Vec<Convex>)>,
    /// All parts are low enough to pass below the print head.
    low: bool,
    /// Convex pieces that dented outlines may be cut into.
    max_pieces: usize,
    /// Merged regions for pairs of concave shapes.
    regions: RwLock<FxHashMap<(ShapeId, ShapeId), Arc<MultiPolygon>>>,
}

/// How two parts keep apart.
struct Distance {
    gap: f64,
    /// Parts are at least this far apart in depth, however far apart they are in width.
    band: Option<f64>,
}

impl<'a> Arena<'a> {
    /// `items` are those still to be placed; the others are left out of `class_of`.
    pub fn new(plate: &'a Plate, all: &[Item], items: &[usize], options: &'a Options) -> Self {
        let hull = convex_hull(plate.area.iter().copied());
        let bounds = if hull.is_empty() { Rect::new(Point::ZERO, Point::ZERO) } else { hull.bounds() };
        let mut classes: Vec<Class> = Vec::new();
        let mut class_of = vec![u32::MAX; all.len()];
        for &i in items {
            let item = Item { priority: 0, ..all[i].clone() };
            let known = classes.iter().position(|c| c.item == item).unwrap_or_else(|| {
                classes.push(Class { item, kind: Kind::Part, shapes: Vec::new() });
                classes.len() - 1
            });
            class_of[i] = known as u32;
        }
        let mut keep_outs: Vec<_> = plate
            .keep_outs
            .iter()
            .map(|k| (k, convex_pieces(&k.area.merged()).into_iter().filter_map(Convex::new).collect()))
            .collect();
        // What a dented plate lacks of its hull.
        let dents = convex_pieces(&hull.difference(&plate.area));
        let dents: Vec<Convex> = dents.into_iter().filter_map(Convex::new).collect();
        static PLATE_EDGE: KeepOut =
            KeepOut { area: MultiPolygon::new(), gap: 0.0, nozzle: None, heights: None, soft: false };
        if !dents.is_empty() {
            keep_outs.push((&PLATE_EDGE, dents));
        }
        let low = options.by_object.is_some_and(|c| {
            let fixed = plate.fixed.iter().map(|f| f.part.height);
            items.iter().map(|&i| all[i].height).chain(fixed).all(|h| h < c.nozzle_height)
        });
        let size = bounds.size().as_f64();
        let mut arena = Self {
            options,
            classes,
            class_of,
            fixed: Vec::new(),
            tower: None,
            tower_always: plate.tower.as_ref().is_some_and(|t| t.always),
            target: bounds.min.as_f64() + size * options.center,
            bounds,
            bed: Bed::new(&hull),
            keep_outs,
            low,
            max_pieces: 1,
            regions: RwLock::default(),
        };
        let mut classes = std::mem::take(&mut arena.classes);
        if options.by_object.is_none() {
            let dented = classes.iter().filter(|c| {
                let outline = &c.item.outline;
                is_dented(outline, &convex_hull(outline.points().iter().copied()))
            });
            // The work grows with the square of the number of pieces of all shapes together.
            let budget = if options.rotate { 270 } else { 750 };
            arena.max_pieces = (budget / dented.count().max(1)).min(24);
        }
        if let Some(tower) = plate.tower.as_ref().filter(|t| t.pose.is_none()) {
            arena.tower = Some(classes.len() as u32);
            let item = Item { outline: tower.outline.clone(), reach: tower.reach, ..Item::default() };
            classes.push(Class { item, kind: Kind::Tower(tower.low), shapes: Vec::new() });
        }
        classes.par_iter_mut().for_each(|class| class.shapes = arena.shapes(class));

        let parts = plate.fixed.iter().map(|f| {
            let pose = Pose { rotation: f.part.rotation, offset: f.offset };
            (f.part.clone(), Kind::Part, pose)
        });
        let tower = plate.tower.iter().filter_map(|t| {
            let item = Item { outline: t.outline.clone(), reach: t.reach, ..Item::default() };
            Some((item, Kind::Tower(t.low), t.pose?))
        });
        for (item, kind, pose) in parts.chain(tower) {
            if let Some(shape) = arena.shape(&item, pose.rotation) {
                let id = (classes.len() as u32, 0);
                arena.fixed.push(Placed { shape: id, offset: pose.offset, item: usize::MAX });
                classes.push(Class { item, kind, shapes: vec![shape] });
            }
        }
        arena.classes = classes;
        arena
    }

    pub fn class(&self, shape: ShapeId) -> &Class {
        &self.classes[shape.0 as usize]
    }

    pub fn shape_at(&self, shape: ShapeId) -> &Shape {
        &self.class(shape).shapes[shape.1 as usize]
    }

    pub fn bounds_of(&self, placed: &Placed) -> Rect {
        self.shape_at(placed.shape).bounds.translated(placed.offset)
    }

    /// The rotations worth trying, and those among them that fit.
    fn shapes(&self, class: &Class) -> Vec<Shape> {
        let item = &class.item;
        let present = item.rotation;
        let nearest = |angle: f64, period: f64| angle + ((present - angle) / period).round() * period;
        let long_side = self.options.align_to_y.then(|| long_side(&item.outline)).flatten();
        let turnable = class.kind == Kind::Part;
        let mut rotations = match long_side {
            Some(angle) if turnable => {
                let upright = nearest(FRAC_PI_2 - angle, PI);
                if self.options.rotate { vec![upright, upright + PI] } else { vec![upright] }
            }
            _ if turnable && self.options.rotate => {
                let straight = min_area_rect(item.outline.points().iter().copied()).map_or(0.0, |r| -r.angle);
                let first = nearest(straight, FRAC_PI_2);
                [0.0, 1.0, -1.0, 2.0].map(|k| first + k * FRAC_PI_2).to_vec()
            }
            _ => vec![present],
        };
        rotations.iter_mut().for_each(|r| *r = if (*r - present).abs() < 1e-9 { present } else { *r });

        let mut shapes: Vec<Shape> = Vec::new();
        for rotation in rotations {
            let Some(shape) = self.shape(item, rotation) else { return Vec::new() };
            if !shapes.iter().any(|s| s.covers_same(&shape)) {
                shapes.push(shape);
            }
        }
        for shape in &mut shapes {
            self.find_room(item, shape);
        }
        let full = self.margin(item);
        if shapes.iter().any(|s| s.fits() && s.margin == full && s.avoids_soft) {
            shapes.retain(|s| s.fits() && s.margin == full && s.avoids_soft);
        } else if shapes.iter().any(Shape::fits) {
            shapes.retain(Shape::fits);
        } else {
            shapes.clear();
            if self.options.rotate && turnable {
                shapes.extend(self.diagonal(item));
            }
        }
        shapes
    }

    /// Looks for any rotation at which a large item fits.
    // Orca: Arrange.cpp::fit_into_box_rotation
    fn diagonal(&self, item: &Item) -> Option<Shape> {
        let hull = convex_hull(item.outline.points().iter().copied());
        let room = |degrees: i32| {
            let rotation = item.rotation + f64::from(degrees).to_radians();
            let turned: Vec<Point> = hull.iter().map(|p| p.rotated(Rotation::new(rotation))).collect();
            let skirt = units(self.options.skirt) - SLACK;
            Some((self.bed.room(&self.bed.insets(&turned, skirt))?.area(), rotation))
        };
        let (_, rotation) = (1..360).filter_map(room).reduce(|a, b| if b.0 > a.0 { b } else { a })?;
        let mut shape = self.shape(item, rotation)?;
        self.find_room(item, &mut shape);
        shape.fits().then_some(shape)
    }

    fn margin(&self, item: &Item) -> f64 {
        units(self.options.skirt) + units(self.options.edge_margin) + units(item.reach) - SLACK
    }

    fn shape(&self, item: &Item, rotation: f64) -> Option<Shape> {
        let mut outline = item.outline.clone();
        outline.points_mut().rotate(Rotation::new(rotation));
        let hull = convex_hull(outline.points().iter().copied());
        let pieces = cover(&outline, &hull, self.max_pieces);
        let pieces: Vec<Convex> = pieces.iter().filter_map(|p| Convex::new(p.iter().copied())).collect();
        let mirrored = |p: &Convex| Convex::new(p.points().map(|p| Point::new(-p.x, -p.y)));
        (hull.len() >= 3).then(|| Shape {
            rotation: rotation.rem_euclid(TAU),
            bounds: hull.bounds(),
            mirrored: pieces.iter().filter_map(mirrored).collect(),
            pieces,
            hull,
            room: MultiPolygon::new(),
            margin: 0.0,
            avoids_soft: true,
        })
    }

    /// Finds the positions on the empty plate. Gives up soft keep-outs first, then as little of the margin as it can.
    fn find_room(&self, item: &Item, shape: &mut Shape) {
        let (skirt, full) = (units(self.options.skirt) - SLACK, self.margin(item));
        let room = |shape: &Shape| {
            let room = self.bed.room(&self.bed.insets(&shape.hull, shape.margin));
            let mut blocked = Vec::new();
            self.keep_out(item, shape, Vector::ZERO, &mut blocked);
            room.map_or_else(MultiPolygon::new, |r| {
                if blocked.is_empty() { r.merged() } else { r.difference(&blocked) }
            })
        };
        for avoids_soft in [true, false] {
            (shape.margin, shape.avoids_soft) = (full, avoids_soft);
            shape.room = room(shape);
            if shape.fits() {
                return;
            }
        }
        shape.margin = skirt;
        shape.room = room(shape);
        if !shape.fits() {
            return;
        }
        let (mut fits, mut too_much) = (skirt, full);
        while too_much - fits > SLACK {
            shape.margin = f64::midpoint(fits, too_much);
            let found = room(shape);
            if found.is_empty() {
                too_much = shape.margin;
            } else {
                fits = shape.margin;
                shape.room = found;
            }
        }
        shape.margin = fits;
    }

    /// Adds the positions at which a shape would lie on a keep-out, moved by `by`.
    fn keep_out(&self, item: &Item, shape: &Shape, by: Vector, out: &mut Vec<Polygon>) {
        for (keep_out, pieces) in &self.keep_outs {
            let heights = keep_out.heights.is_none_or(|(low, high)| {
                item.bottom <= low.max(high) && item.bottom + item.height >= low.min(high)
            });
            let nozzle = keep_out.nozzle.is_none_or(|n| item.nozzles.is_empty() || item.nozzles.contains(&n));
            if !heights || !nozzle || (keep_out.soft && !shape.avoids_soft) {
                continue;
            }
            // The edge of a dented plate counts as an edge, and brims may reach into soft areas.
            let gap = if keep_out.area.is_empty() {
                shape.margin
            } else if keep_out.soft {
                units(keep_out.gap)
            } else {
                units(keep_out.gap) + units(item.reach)
            };
            for piece in pieces {
                out.extend(shape.mirrored.iter().map(|m| moved(no_fit(piece, m, gap), by)));
            }
        }
    }

    fn distance(&self, a: &Class, b: &Class) -> Distance {
        let reach = units(a.item.reach) + units(b.item.reach);
        let gap = self.options.spacing.map_or(reach, units);
        let never = Distance { gap, band: Some(f64::INFINITY) };
        let low_tower = match (a.kind, b.kind) {
            (Kind::Tower(Some(c)), Kind::Part) => Some((c, &b.item)),
            (Kind::Part, Kind::Tower(Some(c))) => Some((c, &a.item)),
            _ => None,
        };
        // Orca: Print.cpp::compacted_wipe_tower_clearance
        if let Some((c, part)) = low_tower {
            if part.height > c.lid_height {
                return never;
            }
            let radius = if part.height <= c.nozzle_height { c.nozzle_radius } else { c.radius };
            let band = (part.height > c.rod_height).then(|| units(c.rod_distance));
            return Distance { gap: gap.max(units(radius)), band };
        }
        // Orca: Print.cpp::sequential_print_clearance_valid. Low parts print first, so only two high ones can conflict.
        if let Some(c) = self.options.by_object
            && (a.kind, b.kind) == (Kind::Part, Kind::Part)
        {
            let lower = a.item.height.min(b.item.height);
            if lower > c.lid_height {
                return never;
            }
            // Which of them prints first is not known yet.
            let reach = (a.item.high_reach + b.item.reach).max(b.item.high_reach + a.item.reach);
            let radius = if self.low { c.nozzle_radius } else { c.radius };
            let band = (lower > c.rod_height).then(|| units(c.rod_distance + reach));
            return Distance { gap: gap.max(units(radius + reach)), band };
        }
        Distance { gap, band: None }
    }

    /// Adds the positions at which `shape` would be too close to a placed part, moved by `by`.
    pub fn blocked(&self, shape: ShapeId, placed: &Placed, by: Vector, out: &mut Vec<Polygon>) {
        let (class, other) = (self.class(shape), self.class(placed.shape));
        let (moving, fixed) = (self.shape_at(shape), self.shape_at(placed.shape));
        let distance = self.distance(class, other);
        let by = by + placed.offset;
        if let Some(band) = distance.band {
            let far = self.bounds.size().as_f64() * 4.0;
            let band = band.min(far.y) - SLACK;
            let low = fixed.bounds.min.as_f64() - moving.bounds.max.as_f64() - DVec2::new(far.x, band);
            let high = fixed.bounds.max.as_f64() - moving.bounds.min.as_f64() + DVec2::new(far.x, band);
            out.push(moved(Rect::new(Point::from_f64(low), Point::from_f64(high)).into(), by));
        }
        let gap = distance.gap - SLACK;
        if let ([a], [b]) = (&fixed.pieces[..], &moving.mirrored[..]) {
            out.push(moved(no_fit(a, b, gap), by));
            return;
        }
        let key = (placed.shape, shape);
        let known = self.regions.read().expect("no panics while held").get(&key).cloned();
        let region = known.unwrap_or_else(|| {
            let pairs =
                fixed.pieces.iter().flat_map(|a| moving.mirrored.iter().map(move |b| no_fit(a, b, gap)));
            let region = Arc::new(pairs.collect::<Vec<_>>().merged());
            self.regions.write().expect("no panics while held").insert(key, region.clone());
            region
        });
        out.extend(region.rings().map(|ring| moved(ring.to_polygon(), by)));
    }

    /// On a belt, everything before the end of a placed part of other filaments. Parts then form one run per filament.
    // Orca: Arrange.cpp::objfunc, params.is_belt
    pub fn behind(&self, shape: ShapeId, placed: &Placed) -> Option<Polygon> {
        let belt = self.options.belt?;
        let (class, other) = (self.class(shape), self.class(placed.shape));
        let within = |a: &[u16], b: &[u16]| a.iter().all(|f| b.contains(f));
        let (mine, theirs) = (&class.item.filaments, &other.item.filaments);
        if other.kind != Kind::Part || within(mine, theirs) || within(theirs, mine) {
            return None;
        }
        let far = self.bounds.size().as_f64() * 4.0;
        let (own, other_bounds) = (self.shape_at(shape).bounds, self.bounds_of(placed));
        let lean = units(other.item.height * belt.lean.max(0.0));
        let mut low = other_bounds.min.as_f64() - own.max.as_f64() - far;
        let mut high = other_bounds.max.as_f64() - own.min.as_f64() + far;
        match (belt.axis, belt.reversed) {
            (Axis::X, false) => high.x += lean - far.x,
            (Axis::Y, false) => high.y += lean - far.y,
            (Axis::X, true) => low.x += far.x - lean,
            (Axis::Y, true) => low.y += far.y - lean,
        }
        Some(Rect::new(Point::from_f64(low), Point::from_f64(high)).into())
    }

    /// Moves all parts together so that their middle gets as close to the target as possible.
    pub fn settle(&self, parts: &mut [Placed], keep: Option<Axis>) {
        let bounds = parts.iter().fold(Rect::EMPTY, |b, p| b.union(self.bounds_of(p)));
        if bounds.is_empty() {
            return;
        }
        let mut wanted = self.target - bounds.center().as_f64();
        match keep {
            Some(Axis::X) => wanted.x = 0.0,
            Some(Axis::Y) => wanted.y = 0.0,
            None => {}
        }
        // The part that comes closest to each side of the plate decides.
        let mut insets = vec![f64::NEG_INFINITY; self.bed.side_count()];
        let mut blocked = Vec::new();
        for part in parts.iter() {
            let shape = self.shape_at(part.shape);
            let own = self.bed.insets(&shape.hull, shape.margin);
            for (i, (inset, own)) in insets.iter_mut().zip(own).enumerate() {
                *inset = inset.max(own - self.bed.along(i, part.offset));
            }
            self.keep_out(&self.class(part.shape).item, shape, -part.offset, &mut blocked);
            for fixed in &self.fixed {
                self.blocked(part.shape, fixed, -part.offset, &mut blocked);
            }
        }
        let Some(room) = self.bed.room(&insets) else { return };
        let room = if blocked.is_empty() { room.merged() } else { room.difference(&blocked) };
        let wanted = Point::from_f64(wanted);
        let shift = if room.contains(wanted) {
            wanted
        } else {
            let near =
                room.iter().filter_map(|r| r.closest_point(wanted)).min_by_key(|p| p.distance_sq(wanted));
            near.unwrap_or(Point::ZERO)
        };
        // Along a belt the parts stay where they are.
        if keep.is_some_and(|axis| if axis == Axis::X { shift.x != 0 } else { shift.y != 0 }) {
            return;
        }
        parts.iter_mut().for_each(|p| p.offset = p.offset + vector(shift));
    }
}

impl Shape {
    fn fits(&self) -> bool {
        !self.room.is_empty()
    }

    /// Whether turning gave the same shape again, as it does for rectangles and circles.
    fn covers_same(&self, other: &Self) -> bool {
        const CLOSE: i64 = 200;
        let same = |a: &Convex, b: &Convex| {
            a.len() == b.len()
                && a.points().zip(b.points()).all(|(p, q)| {
                    let d = (p - self.bounds.min) - (q - other.bounds.min);
                    d.x.abs() <= CLOSE && d.y.abs() <= CLOSE
                })
        };
        self.pieces.len() == other.pieces.len()
            && self.pieces.iter().all(|p| other.pieces.iter().any(|q| same(p, q)))
    }
}

/// The direction of the long side of an outline, unless it is about as long as it is wide.
// Orca: Arrange.cpp::update_selected_items_axis_align
fn long_side(outline: &MultiPolygon) -> Option<f64> {
    let hull = convex_hull(outline.points().iter().copied());
    let [(axis, long), (_, short)] = rslicer_geometry::Moments::of_ring(&hull).principal_axes()?;
    ((short / long).powi(2) <= ROUNDISH).then(|| axis.to_angle())
}

pub fn units(mm: f64) -> f64 {
    if mm.is_nan() { 0.0 } else { mm.clamp(0.0, 1e4) * UNITS_PER_MM }
}

fn moved(mut polygon: Polygon, by: Vector) -> Polygon {
    polygon.translate(by);
    polygon
}
