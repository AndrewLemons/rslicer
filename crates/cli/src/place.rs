//! Finds places for models on plates.

use std::f64::consts::{FRAC_PI_2, PI};

use anyhow::{Result, anyhow, bail};
use rslicer_arrange as arrange;
use rslicer_config::enums::{PrintSequence, PrinterStructure, SupportType};
use rslicer_config::{DynamicConfig, Lookup, keys, queries};
use rslicer_geometry::glam::{DAffine3, DVec2, DVec3};
use rslicer_geometry::{Aabb, AreaOps, Moments, MultiPolygon, Point, Polygon, convex_hull};
use rslicer_mesh::{Monitor, project};
use rslicer_model::{BuildVolume, Document, Instance, Object, Outline, PlateId, SequentialClearance};

use crate::hinted;

/// Of the widest nozzle tip, in mm.
// Orca: libslic3r.h::MAX_OUTER_NOZZLE_DIAMETER
const NOZZLE_RADIUS: f64 = 2.0;
/// Room to the edge of the plate, in mm.
const EDGE_MARGIN: f64 = 1.0;

/// Adds objects to a project. `positions` say where the middle of each goes, or else a single one goes to the middle of
/// the plate, and several are arranged on as many plates as they need.
pub fn place(
    document: &mut Document,
    objects: Vec<Object>,
    config: &DynamicConfig,
    positions: &[DVec2],
) -> Result<()> {
    let volume = BuildVolume::of(config);
    if !positions.is_empty() {
        if positions.len() != objects.len() {
            bail!("there are {} models, but {} positions", objects.len(), positions.len());
        }
        let first = first_plate(document)?;
        for (object, position) in objects.into_iter().zip(positions) {
            add(document, object, first, position.extend(0.0));
        }
        return Ok(());
    }
    let mut turns = Vec::with_capacity(objects.len());
    for object in &objects {
        turns.push(turn(object, config)?);
    }
    if let (1, Some(turn)) = (objects.len(), turns.first()) {
        let first = first_plate(document)?;
        let center = best_place(&volume, config);
        for object in objects {
            add_turned(document, object, first, *turn, center);
        }
        return Ok(());
    }
    // TODO: keep clear of the prime tower once `rslicer-plan` tells its size.
    let items =
        objects.iter().zip(&turns).map(|(o, turn)| item(o, turn, config)).collect::<Result<Vec<_>>>()?;
    let plate = plate(&volume);
    let options = options(config);
    let placed = arrange::arrange(&[], Some(&plate), items.len(), &items, &options, Monitor::NONE)?;
    if let Some((index, reason)) = placed.left_over().next() {
        let reason = match reason {
            arrange::Reason::Empty => "has no volume",
            arrange::Reason::TooHigh => "is too high for the printer",
            arrange::Reason::TooLarge => "is too large for the plate",
            arrange::Reason::NoRoom => "does not fit on a plate",
        };
        return Err(hinted(anyhow!("{} {reason}", objects[index].name), "`rslicer info` shows sizes"));
    }
    // Objects print in the order of the document, which matters if that is one after the other.
    let mut objects: Vec<Option<Object>> = objects.into_iter().map(Some).collect();
    for (index, order) in placed.print_order.iter().enumerate() {
        let plate = match document.plates.iter().nth(index) {
            Some(plate) => plate.id,
            None => document.add_plate(),
        };
        for part in order {
            let arrange::Part::Item(item) = part else { continue };
            if let (Some(object), Ok(placement)) = (objects[*item].take(), placed.placements[*item]) {
                let offset = (Point::ZERO + placement.pose.offset).to_mm();
                let mut transform = turns[*item];
                transform.translation += offset.extend(0.0);
                add_with(document, object, plate, transform);
            }
        }
    }
    Ok(())
}

fn first_plate(document: &Document) -> Result<PlateId> {
    document.plates.first().map(|p| p.id).ok_or_else(|| anyhow!("the project has no plate"))
}

/// Where the middle of a lone object goes.
// Orca: OrcaSlicer.cpp::CLI::run, Arrange.cpp::get_shrink_bedpts
fn best_place(volume: &BuildVolume, config: &DynamicConfig) -> DVec2 {
    let mut area = shared_area(volume).bounds();
    let margin = DVec2::splat(EDGE_MARGIN + queries::skirt_reach(config));
    area.min += margin;
    area.max -= margin;
    area.min + area.size() * config.get_or_default(keys::BEST_OBJECT_POS)
}

/// What all nozzles can reach.
fn shared_area(volume: &BuildVolume) -> Outline {
    let bounds = volume.nozzles.iter().map(|(outline, _)| outline.bounds());
    let shared = bounds.reduce(|a, b| Aabb { min: a.min.max(b.min), max: a.max.min(b.max) });
    match shared {
        Some(shared) if !shared.is_empty() => Outline::Rectangle(shared),
        _ => volume.outline.clone(),
    }
}

/// Turns long objects along the Y axis on printers that move the bed, where they shake less.
// Orca: Arrange.cpp::update_selected_items_axis_align
fn turn(object: &Object, config: &DynamicConfig) -> Result<DAffine3> {
    if config.get_or_default(keys::PRINTER_STRUCTURE) != PrinterStructure::I3 {
        return Ok(DAffine3::IDENTITY);
    }
    let area = outline(object, &DAffine3::IDENTITY)?;
    let points = area.iter().flat_map(|e| e.contour().iter().copied()).collect::<Vec<_>>();
    let hull = convex_hull(points);
    let angle = Moments::of_ring(&hull).covariance().map_or(0.0, |(xx, yy, xy)| {
        let ratio = xx.min(yy) / xx.max(yy);
        // Too round to have a direction.
        if ratio > 0.66 { 0.0 } else { FRAC_PI_2 - (2.0 * xy).atan2(xx - yy) / 2.0 }
    });
    let is_upright = angle.abs() < 0.01 || (angle.abs() - PI).abs() < 0.01;
    Ok(if is_upright { DAffine3::IDENTITY } else { DAffine3::from_rotation_z(angle) })
}

fn add_turned(document: &mut Document, object: Object, plate: PlateId, turn: DAffine3, center: DVec2) {
    let own = object.footprint_center(&turn);
    let transform = DAffine3::from_translation((center - own).extend(0.0)) * turn;
    add_with(document, object, plate, transform);
}

fn add(document: &mut Document, object: Object, plate: PlateId, at: DVec3) {
    add_with(document, object, plate, DAffine3::from_translation(at));
}

fn add_with(document: &mut Document, mut object: Object, plate: PlateId, mut transform: DAffine3) {
    object.rest(&mut transform);
    object.instances = [Instance::new(plate, transform)].into_iter().collect();
    document.insert(object);
}

/// The object as seen from above.
fn outline(object: &Object, by: &DAffine3) -> Result<MultiPolygon> {
    let mut outline = MultiPolygon::default();
    for part in object.solids() {
        let [up, down] = project(part.mesh.mesh(), &(*by * part.transform), Monitor::NONE)?;
        outline = outline.union(&up).union(&down);
    }
    Ok(outline)
}

fn item(object: &Object, turn: &DAffine3, config: &DynamicConfig) -> Result<arrange::Item> {
    let outline = outline(object, turn)?;
    // Orca: Arrange.cpp::update_arrange_params, get_instance_arrange_poly
    let has_support = config.get_or_default(keys::ENABLE_SUPPORT);
    let is_tree =
        matches!(config.get_or_default(keys::SUPPORT_TYPE), SupportType::TreeAuto | SupportType::TreeManual);
    let support = if !has_support {
        1.0
    } else if is_tree {
        12.0
    } else {
        6.0
    };
    let bounds = object.bounds(&DAffine3::IDENTITY);
    Ok(arrange::Item {
        outline,
        height: bounds.size().z,
        reach: config.get_or_default(keys::BRIM_WIDTH).max(support),
        filaments: vec![object.filament() as u16],
        ..arrange::Item::default()
    })
}

fn polygon(points: &[DVec2]) -> Polygon {
    points.iter().map(|p| Point::from_mm(*p)).collect()
}

fn plate(volume: &BuildVolume) -> arrange::Plate {
    let keep_out = |v: &rslicer_config::exclusions::ExcludedVolume| arrange::KeepOut {
        area: polygon(&v.outline).merged(),
        heights: Some((v.z_min, v.z_max)),
        ..arrange::KeepOut::default()
    };
    arrange::Plate {
        area: polygon(&shared_area(volume).points()),
        keep_outs: volume.excluded.iter().map(keep_out).collect(),
        ..arrange::Plate::default()
    }
}

fn options(config: &DynamicConfig) -> arrange::Options {
    let skirt = queries::skirt_reach(config);
    let by_object = (config.get_or_default(keys::PRINT_SEQUENCE) == PrintSequence::ByObject).then(|| {
        let room = SequentialClearance::of(config, skirt);
        arrange::Clearance {
            radius: room.radius + room.skirt,
            nozzle_radius: room.skirt.max(NOZZLE_RADIUS),
            nozzle_height: room.nozzle,
            rod_height: room.rod,
            rod_distance: 0.0,
            lid_height: room.lid,
        }
    });
    let height = config.get_or_default(keys::PRINTABLE_HEIGHT);
    let center = config.get_or_default(keys::BEST_OBJECT_POS);
    arrange::Options {
        skirt,
        by_object,
        center,
        max_height: if height > 0.0 { height } else { f64::INFINITY },
        ..arrange::Options::default()
    }
}
