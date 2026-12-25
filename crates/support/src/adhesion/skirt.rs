use rayon::prelude::*;
use rslicer_config::enums::{DraftShield, PrintSequence, SkirtType};
use rslicer_config::exclusions::Exclusions;
use rslicer_geometry::glam::DVec2;
use rslicer_geometry::{
    AreaOps, EPSILON_MM, MultiPolygon, Point, Polygon, ROUND, UNITS_PER_MM, convex_hull, mm_to_units_f64,
};
use rslicer_print::{
    ChainInfo, FilamentId, GroupInfo, Job, Order, RegionId, Role, SliceError, Toolpaths, Warning,
};

use super::auto_width::Sets;
use super::brim::Area;
use super::{Line, PlacedObject, Plate, Skirt, failed, line};

/// Curves are simplified this much, in units.
const RESOLUTION: f64 = 1000.0;

/// Something that a skirt goes around: a copy, or the prime tower.
struct Item {
    copy: Option<(usize, usize)>,
    hull: Polygon,
}

// Orca: Print.cpp::Print::_make_skirt
pub fn skirts(job: &Job, plate: &Plate<'_>, brims: &[Area]) -> Result<Vec<Skirt>, SliceError> {
    let config = &plate.print.skirt;
    let is_shield = config.draft_shield == DraftShield::Enabled;
    if config.skirt_loops <= 0 || config.skirt_height <= 0 && !is_shield {
        return Ok(Vec::new());
    }
    let line = line(plate, Role::Skirt)?;
    let hulls = hulls(plate, is_shield);
    let mut items = Vec::new();
    for (o, (object, hull)) in plate.objects.iter().zip(&hulls).enumerate().filter(|(_, (_, h))| h.len() >= 3)
    {
        for (c, shift) in object.copies.iter().enumerate() {
            let own = brims.iter().filter(|b| (b.object, b.copy) == (o, c));
            let brim = own.flat_map(|b| b.area.points()).copied();
            let hull = convex_hull(hull.iter().map(|p| *p + *shift).chain(brim));
            items.push(Item { copy: Some((o, c)), hull });
        }
    }
    if items.is_empty() {
        return Ok(Vec::new());
    }
    if !plate.tower.is_empty() {
        items.push(Item { copy: None, hull: convex_hull(plate.tower.points().iter().copied()) });
    }

    let hull_of = |group: &[usize]| convex_hull(group.iter().flat_map(|&i| items[i].hull.iter().copied()));
    let loops = |hull: &Polygon| {
        let loops = loops(plate, hull, &line);
        let count = loops.chain_count();
        if count < usize::try_from(config.skirt_loops).unwrap_or(0) {
            job.warn(Warning::SkirtCut { is_gone: count == 0 });
        }
        loops
    };
    if config.skirt_type == SkirtType::Combined {
        let all: Vec<usize> = (0..items.len()).collect();
        let loops = loops(&hull_of(&all));
        return Ok(if loops.is_empty() { Vec::new() } else { vec![Skirt { copies: Vec::new(), loops }] });
    }
    let reach = config.skirt_distance + f64::from(config.skirt_loops) * line.spacing;
    let mut out = Vec::new();
    for group in groups(&items, mm_to_units_f64(reach), hull_of) {
        let copies: Vec<_> = group.iter().filter_map(|&i| items[i].copy).collect();
        match copies.len() {
            0 => continue,
            1 => {}
            _ if plate.print.sequence.print_sequence == PrintSequence::ByObject => {
                return Err(failed(
                    "skirts around single objects do not fit between them. Move the objects apart, make brims \
                     and skirts smaller, or use one skirt for all",
                ));
            }
            _ => {}
        }
        let loops = loops(&hull_of(&group));
        if !loops.is_empty() {
            out.push(Skirt { copies, loops });
        }
    }
    Ok(out)
}

/// Joins items until the skirts of all groups are clear of each other.
fn groups(items: &[Item], reach: f64, hull_of: impl Fn(&[usize]) -> Polygon) -> Vec<Vec<usize>> {
    let mut sets = Sets::of(items.len());
    loop {
        let groups = sets.groups();
        let around: Vec<MultiPolygon> = groups
            .iter()
            .map(|group| {
                let has_skirt = group.iter().any(|&i| items[i].copy.is_some());
                hull_of(group).offset_with(if has_skirt { reach } else { 0.0 }, ROUND)
            })
            .collect();
        let mut has_changed = false;
        for (i, a) in around.iter().enumerate() {
            for (j, b) in around.iter().enumerate().skip(i + 1) {
                if a.bounds().intersects(b.bounds()) && a.overlaps(b) {
                    sets.join(groups[i][0], groups[j][0]);
                    has_changed = true;
                }
            }
        }
        if !has_changed {
            return groups;
        }
    }
}

/// The hull of each object and its support as high as the skirt goes.
fn hulls(plate: &Plate<'_>, is_shield: bool) -> Vec<Polygon> {
    let top = |o: &PlacedObject<'_>| {
        let layers = o.context.plan.layers();
        let last = if is_shield {
            layers.len()
        } else {
            layers.len().min(usize::try_from(plate.print.skirt.skirt_height).unwrap_or(0))
        };
        last.checked_sub(1).map_or(0.0, |i| layers[i].print_z)
    };
    let top = plate.objects.iter().map(top).fold(0.0, f64::max) + EPSILON_MM;
    let hull = |object: &PlacedObject<'_>| {
        let islands: Vec<&MultiPolygon> = (object.islands.iter())
            .take_while(|(id, _)| object.context.plan[*id].print_z <= top)
            .map(|(_, l)| l.areas())
            .collect();
        let contours = |a: &&MultiPolygon| convex_hull(a.iter().flat_map(|i| i.contour().iter().copied()));
        let support: Vec<&Toolpaths> =
            object.support.iter().take_while(|l| l.print_z <= top).map(|l| &l.toolpaths).collect();
        let of_layers = islands.par_iter().map(contours);
        let of_support = support.par_iter().map(|t| convex_hull(t.points().iter().copied()));
        let all: Vec<Polygon> = of_layers.chain(of_support).collect();
        convex_hull(all.iter().flat_map(|h| h.iter().copied()))
    };
    plate.objects.iter().map(hull).collect()
}

/// Where skirts can be, or nothing if the bed is not known.
fn room(plate: &Plate<'_>) -> MultiPolygon {
    let outline = |points: &[DVec2]| points.iter().map(|p| Point::from_mm(*p)).collect::<Polygon>().merged();
    let bed = &plate.print.bed.printable_area;
    if bed.len() < 3 {
        return MultiPolygon::new();
    }
    let tool = plate
        .filaments
        .first()
        .map_or(0, |f| plate.objects.first().map_or(0, |o| o.context.tools.tool(*f).index()));
    let excluded = Exclusions::from(plate.print).by_extruder();
    let excluded = excluded.get(tool).into_iter().flatten().filter(|v| v.touches_bed());
    excluded.fold(outline(bed), |room, volume| room.difference(&outline(&volume.outline)))
}

/// Loops around a hull, as many as fit on the bed.
fn loops(plate: &Plate<'_>, hull: &Polygon, line: &Line) -> Toolpaths {
    let config = &plate.print.skirt;
    let spacing = line.spacing;
    // In mm of filament per mm of line. Every filament has to be primed with a minimum length.
    let filament = &plate.print.filament;
    let use_of = |f: &FilamentId| {
        let radius = filament.filament_diameter.at(f.index()) / 2.0;
        f64::from(line.style.flow) * filament.filament_flow_ratio.at(f.index())
            / (std::f64::consts::PI * radius * radius)
    };
    let to_prime: Vec<f64> =
        plate.filaments.iter().map(use_of).filter(|u| u.is_finite() && *u > 0.0).collect();
    let (mut current, mut primed) = (0, 0.0);

    let bed = room(plate);
    let mut rings: Vec<Polygon> = Vec::new();
    let mut left = config.skirt_loops;
    let mut distance = config.skirt_distance + spacing / 2.0;
    while left > 0 {
        let around = hull.offset_with(distance * UNITS_PER_MM, ROUND);
        let Some(ring) = around.rings().next().map(|r| r.simplified(RESOLUTION)) else { break };
        // At the edge of the bed the loops get closer together.
        let outside = (config.skirt_loops as f64 - 1.0 - rings.len() as f64).max(0.0);
        let inset = (outside * spacing + f64::from(line.style.width) / 2.0) * UNITS_PER_MM;
        let ring = if bed.is_empty() || ring.difference(&bed).is_empty() {
            ring
        } else {
            let within = rings.last().unwrap_or(hull).offset_with(0.99 * spacing * UNITS_PER_MM, ROUND);
            let cut = ring.intersection(&bed.offset(-inset));
            let largest = cut.iter().max_by(|a, b| a.contour().area().total_cmp(&b.contour().area()));
            match largest.map(|area| area.contour().to_polygon()) {
                Some(ring) if within.difference(&ring).is_empty() => ring,
                _ => break,
            }
        };
        let length = ring.length() / UNITS_PER_MM;
        rings.push(ring);
        distance += spacing;
        left -= 1;
        if config.min_skirt_length > 0.0
            && let Some(used) = to_prime.get(current)
        {
            primed += length * used;
            if primed < config.min_skirt_length {
                left = left.max(1);
            } else if current + 1 < to_prime.len() {
                (current, primed) = (current + 1, 0.0);
            }
        }
    }
    let mut out = Toolpaths::default();
    let mut group = out.group(GroupInfo::without_island(RegionId(0), Order::Fixed));
    for ring in rings.iter().rev() {
        group.ring(&line.style, ring, ChainInfo::LOOP);
    }
    drop(group);
    out
}
