use std::f64::consts::PI;

use rayon::prelude::*;
use rslicer_config::enums::{BrimType, PrintSequence};
use rslicer_config::exclusions::{Exclusion, Exclusions};
use rslicer_geometry::{
    AreaIndex, AreaOps, DisjointSets, EPSILON, ExPolygonRef, MultiPolygon, Point, Polygon, ROUND, Rect,
    RectIndex, UNITS_PER_MM, Vector, loops_outside_in, mm_to_units_f64,
};
use rslicer_print::{
    ChainInfo, FilamentId, FlowRole, GroupInfo, Job, LayerId, ObjectContext, Order, RegionId, Role,
    SliceError, Toolpaths,
};

use super::auto_width;
use super::{Brim, Ear, Line, PlacedObject, Plate, line};

/// Loops are simplified this much, in units.
const RESOLUTION: f64 = 1250.0;

/// Whether an object can have a brim, though it may turn out not to need one.
// Orca: Print.hpp::PrintObject::has_brim
pub fn has_brim(object: &ObjectContext, has_ears: bool) -> bool {
    let brim = &object.config.brim;
    let wants = match brim.r#type {
        BrimType::None => false,
        BrimType::Auto => true,
        BrimType::Painted => has_ears,
        _ => brim.width > 0.0,
    };
    wants && object.slicing.raft.is_none()
}

/// The brim of a copy, on the plate.
pub struct Area {
    pub object: usize,
    pub copy: usize,
    pub area: MultiPolygon,
    bounds: Rect,
}

impl Area {
    fn new(object: usize, copy: usize, area: MultiPolygon) -> Self {
        Self { object, copy, bounds: area.bounds(), area }
    }
}

/// What the first layer of an object looks like, in its own coordinates.
struct Base {
    brim: MultiPolygon,
    /// Where no brim may be, that of others included.
    taken: MultiPolygon,
    /// What a brim has to touch to be of use.
    islands: MultiPolygon,
}

/// The area of the brim of every copy that has one.
// Orca: Brim.cpp::outer_inner_brim_area
pub fn areas(job: &Job, plate: &Plate<'_>) -> Result<Vec<Area>, SliceError> {
    if !plate.objects.iter().any(|o| has_brim(o.context, !o.ears.is_empty())) {
        return Ok(Vec::new());
    }
    let line = line(plate, Role::Brim)?;
    let spacing = mm_to_units_f64(line.spacing);
    let bases: Vec<Base> = plate.objects.par_iter().map(|o| base(o, spacing)).collect();
    job.check()?;

    let copies: Vec<(usize, usize, Vector)> = (plate.objects.iter().enumerate())
        .flat_map(|(o, object)| object.copies.iter().enumerate().map(move |(c, &shift)| (o, c, shift)))
        .collect();
    let forbidden: Vec<MultiPolygon> =
        plate.objects.par_iter().map(|o| off_limits(plate, o.context, &line)).collect();
    // Finds the copies of which some part reaches into a place.
    let index = |of: fn(&Base) -> &MultiPolygon| {
        let bounds: Vec<Rect> = bases.iter().map(|b| of(b).bounds()).collect();
        RectIndex::new(copies.iter().map(|(object, _, shift)| bounds[*object].translated(*shift)).collect())
    };
    let taken_index = index(|b| &b.taken);
    let mut areas: Vec<Area> = copies
        .par_iter()
        .filter(|(o, ..)| !bases[*o].brim.is_empty())
        .map(|&(object, copy, shift)| {
            let area = translated(&bases[object].brim, shift);
            let near = taken_index.near(area.bounds()).into_iter().map(|copy| copies[copy]);
            let mut taken: Vec<MultiPolygon> =
                near.map(|(object, _, shift)| translated(&bases[object].taken, shift)).collect();
            if plate.tower.bounds().intersects(area.bounds()) {
                taken.push(plate.tower.clone());
            }
            let area = area.difference(&(&taken, &forbidden[object]));
            Area::new(object, copy, area)
        })
        .collect();
    job.check()?;

    // Without anything to hold on to, a piece of brim is of no use.
    let islands: Vec<AreaIndex<&MultiPolygon>> = bases.iter().map(|b| AreaIndex::new(&b.islands)).collect();
    let copy_index = index(|b| &b.islands);
    let pieces: Vec<ExPolygonRef<'_>> = areas.iter().flat_map(|a| a.area.iter()).collect();
    let piece_index = RectIndex::new(pieces.iter().map(|p| p.bounds()).collect());
    let holds: Vec<bool> = (0..pieces.len())
        .into_par_iter()
        .map(|i| {
            let reach = pieces[i].offset_with(2.0 * spacing, ROUND);
            let bounds = reach.bounds();
            let holds_copy = |copy: usize| {
                let (object, _, shift) = copies[copy];
                let near = islands[object].within(bounds.translated(-shift));
                !near.is_empty() && reach.overlaps(&translated(&near, shift))
            };
            copy_index.near(bounds).into_iter().any(holds_copy)
                || piece_index.near(bounds).into_iter().any(|j| i != j && reach.overlaps(&pieces[j]))
        })
        .collect();
    let mut holds = holds.into_iter();
    let mut useful = Vec::with_capacity(areas.len());
    for area in &areas {
        useful.push(area.area.iter().filter(|_| holds.next() == Some(true)).collect::<MultiPolygon>());
    }
    for (area, useful) in areas.iter_mut().zip(useful) {
        *area = Area::new(area.object, area.copy, useful);
    }
    if !combines(plate) {
        // Every line is printed once: whoever comes first has it.
        for i in 1..areas.len() {
            let (before, rest) = areas.split_at_mut(i);
            let own = &mut rest[0];
            let taken: Vec<&MultiPolygon> =
                before.iter().filter(|a| a.bounds.intersects(own.bounds)).map(|a| &a.area).collect();
            if !taken.is_empty() {
                *own = Area::new(own.object, own.copy, own.area.difference(&taken));
            }
        }
    }
    areas.retain(|a| !a.area.is_empty());
    Ok(areas)
}

/// Neighbors that are printed one after another do not share a brim.
fn combines(plate: &Plate<'_>) -> bool {
    plate.print.brim.combine && plate.print.sequence.mode != PrintSequence::ByObject
}

fn translated(area: &MultiPolygon, by: Vector) -> MultiPolygon {
    let mut area = area.clone();
    area.translate(by);
    area
}

/// Where the nozzle that prints the brim cannot go, on the plate.
// Orca: Print.cpp::Print::get_extruder_printable_polygons, bed_exclusion_footprints
fn off_limits(plate: &Plate<'_>, object: &ObjectContext, line: &Line) -> MultiPolygon {
    let tool = object.tools.tool(filament(object)).index();
    let outline = |points: &[rslicer_geometry::glam::DVec2]| {
        points.iter().map(|p| Point::from_mm(*p)).collect::<Polygon>()
    };
    let own = plate.print.extruder.printable_area.get(tool).map(|a| &a[..]).filter(|a| a.len() >= 3);
    let mut out = Vec::new();
    for printable in
        [Some(&plate.print.bed.printable_area[..]).filter(|a| a.len() >= 3), own].into_iter().flatten()
    {
        let printable = outline(printable).merged();
        out.push(printable.offset(30.0 * UNITS_PER_MM).difference(&printable));
    }
    let volumes = Exclusions::from(plate.print).by_extruder();
    let clearance =
        (f64::from(line.style.width) - line.spacing).max(0.0) / 2.0 * UNITS_PER_MM + f64::from(EPSILON);
    for volume in volumes.get(tool).into_iter().flatten().filter(|v| v.touches_bed()) {
        let area = outline(&volume.outline).merged();
        out.push(if volume.kind == Exclusion::Collision { area.offset(clearance) } else { area });
    }
    out.merged()
}

/// The filament for the brim of an object: that of its outer walls on the bed.
// Orca: Print.cpp::getObjectExtruderMap
fn filament(object: &ObjectContext) -> FilamentId {
    let all = object.region_ids().map(|r| object.filament(r, FlowRole::OuterWall));
    all.min().unwrap_or_default()
}

fn base(object: &PlacedObject<'_>, spacing: f64) -> Base {
    let (context, brim) = (object.context, &object.context.config.brim);
    let empty = MultiPolygon::new();
    let raw = object.islands.get(LayerId::FIRST).map_or(&empty, |l| l.areas());
    let raw = if context.slicing.raft.is_some() { &empty } else { raw };
    let elephant_foot = &context.config.elephant_foot;
    let follows =
        brim.follow_compensated_outline && elephant_foot.compensation > 0.0 && elephant_foot.layers > 0;
    let compensated = || {
        object.outlines.get(LayerId::FIRST).map(|o| o.all().closed(f64::from(EPSILON))).unwrap_or_default()
    };
    let outline = if follows { &compensated() } else { raw };

    let gap = mm_to_units_f64(brim.gap);
    let kind = if has_brim(context, !object.ears.is_empty()) { brim.r#type } else { BrimType::None };
    let has_ears = matches!(kind, BrimType::Ears | BrimType::Painted);
    let outer = has_ears
        || matches!(kind, BrimType::Outer | BrimType::OuterAndInner | BrimType::Auto | BrimType::LeadingEdge);
    let inner =
        matches!(kind, BrimType::Inner | BrimType::OuterAndInner) || has_ears && !brim.ears.outer_only;

    let islands: Vec<ExPolygonRef<'_>> = outline.iter().collect();
    let taken_by = |island: &ExPolygonRef<'_>| {
        // Brims of neighbors keep off sides without a brim of their own.
        let around = |on: bool| if on { gap } else { spacing.max(gap) };
        let filled = island.contour().offset_with(around(outer), ROUND);
        let holes: Vec<MultiPolygon> = holes(*island).map(|h| h.offset_with(-around(inner), ROUND)).collect();
        filled.difference(&holes)
    };
    let mut taken: Vec<MultiPolygon> = islands.par_iter().map(taken_by).collect();
    let support = object.support.first().filter(|_| context.slicing.raft.is_none());
    taken.extend(support.map(|s| s.islands.clone()));

    let mut parts: Vec<MultiPolygon> = Vec::new();
    if outer || inner {
        let ears = ears_by_island(object, raw, outline, follows);
        let brim_of = |(i, width): (usize, Width)| {
            let mut parts = Vec::new();
            let Some(&island) = islands.get(i) else { return parts };
            let corners = |ring: &MultiPolygon, width: f64| corners(brim, ring, width - gap - spacing);
            if outer {
                let start = island.contour().offset_with(gap, ROUND);
                let end = match kind {
                    BrimType::Painted => ears[i].clone(),
                    BrimType::Ears => corners(&start, width.around),
                    _ => start.offset_with(width.around, ROUND),
                };
                parts.push(end.difference(&start));
            }
            for hole in holes(island).filter(|_| inner) {
                let start = hole.offset(-gap);
                let end = hole.offset(-gap - width.within);
                let filled = match kind {
                    BrimType::Painted => ears[i].intersection(&hole),
                    // Seen from the hole, the corners of the object are those that point inwards.
                    BrimType::Ears => corners(&inside_out(&start), width.within).intersection(&hole),
                    _ => start,
                };
                parts.push(filled.difference(&end));
            }
            parts
        };
        parts = widths(object, raw, outline, spacing).into_par_iter().flat_map_iter(brim_of).collect();
    }
    Base { brim: parts.merged(), taken: taken.merged(), islands: outline.offset_with(gap, ROUND) }
}

fn holes(island: ExPolygonRef<'_>) -> impl Iterator<Item = Polygon> {
    island.holes().map(|h| {
        let mut hole = h.to_polygon();
        hole.make_ccw();
        hole
    })
}

/// The rings of an area, reversed.
fn inside_out(area: &MultiPolygon) -> MultiPolygon {
    let mut out = MultiPolygon::new();
    for ring in area.rings() {
        let mut ring = ring.to_polygon();
        ring.points.reverse();
        out.push(rslicer_geometry::ExPolygon::new(ring).as_ref());
    }
    out
}

/// The widths of a brim in units, always for an even number of lines.
struct Width {
    around: f64,
    within: f64,
}

fn widths(
    object: &PlacedObject<'_>,
    raw: &MultiPolygon,
    outline: &MultiPolygon,
    spacing: f64,
) -> Vec<(usize, Width)> {
    let even = |width: f64| (width / spacing / 2.0 + 1e-6).floor() * spacing * 2.0;
    let brim = &object.context.config.brim;
    if brim.r#type != BrimType::Auto {
        let width = even(mm_to_units_f64(brim.width));
        return (0..outline.len()).map(|i| (i, Width { around: width, within: width })).collect();
    }
    let mut out = Vec::new();
    for body in auto_width::bodies(object) {
        let rings = body.islands.iter().filter_map(|&i| raw.get(i)).flat_map(|a| a.rings());
        let moments = rslicer_geometry::Moments::of_rings(rings);
        let bounds = body.islands.iter().filter_map(|&i| raw.get(i));
        let bounds = bounds.fold(Rect::EMPTY, |all, a| all.union(a.bounds()));
        let width = auto_width::width(object.context, &moments, bounds, body.height);
        let width = even(mm_to_units_f64(width));
        for (i, island) in outline.iter().enumerate() {
            let on_body = |j: &usize| {
                raw.get(*j).is_some_and(|r| {
                    std::ptr::eq(raw, outline) && i == *j
                        || !std::ptr::eq(raw, outline) && island.contour().iter().any(|p| r.contains(*p))
                })
            };
            if !body.islands.iter().any(on_body) {
                continue;
            }
            // Thin walls that are not low get some brim in any case.
            let is_thin = island.area() / island.contour().length() < mm_to_units_f64(1.1);
            let extra =
                if body.height > 10.0 && is_thin && width < spacing { even(5.0 * UNITS_PER_MM) } else { 0.0 };
            let size = island.bounds().size();
            let size = size.x.max(size.y) as f64;
            out.push((i, Width { around: even((width + extra).min(size)), within: width }));
        }
    }
    out
}

/// Discs in all corners that are sharp enough. `rings` has the object to its left.
// Orca: Brim.cpp::make_brim_ears_auto
fn corners(brim: &rslicer_config::object::Brim, rings: &MultiPolygon, radius: f64) -> MultiPolygon {
    if radius <= 0.0 {
        return MultiPolygon::new();
    }
    let min_turn = (180.0 - brim.ears.max_angle) / 180.0 * PI;
    let mut discs = Vec::new();
    for ring in rings.rings() {
        let mut ring = ring.to_polygon();
        if brim.ears.detection_radius > 0.0 {
            let simple = ring.simplified(mm_to_units_f64(brim.ears.detection_radius));
            // Fewer corners than a square has are not simplified any more.
            if simple.len() >= 4 {
                ring = simple;
            }
        }
        discs.extend(ring.left_turns(min_turn).map(|i| disc(ring[i], radius)));
    }
    discs.merged()
}

fn disc(center: Point, radius: f64) -> Polygon {
    let mut disc = Polygon::regular(radius, 24);
    disc.points.iter_mut().for_each(|p| *p += center.to_vector());
    disc
}

/// The discs placed by hand, by the island they are on or nearest to.
// Orca: Brim.cpp::make_brim_ears
fn ears_by_island(
    object: &PlacedObject<'_>,
    raw: &MultiPolygon,
    outline: &MultiPolygon,
    follows: bool,
) -> Vec<MultiPolygon> {
    let mut discs: Vec<Vec<Polygon>> = vec![Vec::new(); outline.len()];
    if object.context.config.brim.r#type == BrimType::Painted {
        for &Ear { center, radius } in object.ears {
            // The outline may have moved away from under the ear.
            let own = raw.iter().find(|i| i.contains(center)).filter(|_| follows);
            let on = |i: ExPolygonRef<'_>| own.is_none_or(|own| i.contour().iter().any(|p| own.contains(*p)));
            let nearest = |i: ExPolygonRef<'_>| i.closest_point(center).unwrap_or(center);
            let islands = outline.iter().enumerate();
            let island = islands.min_by_key(|(_, i)| (!on(*i), nearest(*i).distance_sq(center)));
            if let Some((i, island)) = island {
                let center = if follows { nearest(island) } else { center };
                discs[i].push(disc(center, mm_to_units_f64(radius)));
            }
        }
    }
    discs.into_iter().map(|d| d.merged()).collect()
}

/// Fills areas with loops. Neighbors share one brim if the settings say so.
// Orca: Print.cpp::Print::_make_skirt
pub fn brims(plate: &Plate<'_>, areas: Vec<Area>) -> Result<Vec<Brim>, SliceError> {
    if areas.is_empty() {
        return Ok(Vec::new());
    }
    let line = line(plate, Role::Brim)?;
    let spacing = mm_to_units_f64(line.spacing);
    let mut sets = DisjointSets::new(areas.len());
    if combines(plate) {
        for i in 0..areas.len() {
            let reach = areas[i].area.offset_with(2.0 * spacing, ROUND);
            let bounds = reach.bounds();
            for (j, other) in areas.iter().enumerate().skip(i + 1) {
                if other.bounds.intersects(bounds) && reach.overlaps(&other.area) {
                    sets.join(i, j);
                }
            }
        }
    }
    let brim = |group: &Vec<usize>| {
        let all: Vec<&MultiPolygon> = group.iter().map(|&i| &areas[i].area).collect();
        let area = match all[..] {
            [one] => one.clone(),
            _ => {
                let gap = mm_to_units_f64(plate.print.slicing.resolution).max(f64::from(EPSILON));
                all.offset_twice(gap, -gap, ROUND)
            }
        };
        Brim {
            copies: group.iter().map(|&i| (areas[i].object, areas[i].copy)).collect(),
            filament: filament(plate.objects[areas[group[0]].object].context),
            loops: loops(&area, &line),
        }
    };
    Ok(sets.members().par_iter().map(brim).collect())
}

// Orca: Brim.cpp::tryExPolygonOffset, makeBrimInfillImpl
fn loops(area: &MultiPolygon, line: &Line) -> Toolpaths {
    let spacing = mm_to_units_f64(line.spacing);
    let mut rings: Vec<Polygon> = Vec::new();
    let mut inside = area.simplify(RESOLUTION).offset_with(-0.5 * spacing, ROUND).simplify(RESOLUTION);
    while !inside.is_empty() {
        rings.extend(inside.rings().map(|r| r.to_polygon()));
        // Narrow remains get no loop: opening removes them.
        inside = inside.offset_twice(-1.3 * spacing, 0.3 * spacing, ROUND).simplify(RESOLUTION);
    }
    let mut out = Toolpaths::default();
    let mut group = out.group(GroupInfo::without_island(RegionId(0), Order::Fixed));
    for ring in loops_outside_in(&rings) {
        group.ring(&line.style, &ring, ChainInfo::LOOP);
    }
    drop(group);
    out.shrink_to_fit();
    out
}
