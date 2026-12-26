//! Finds places for models on plates.

use std::f64::consts::{FRAC_PI_2, PI};

use anyhow::{Result, anyhow, bail};
use rslicer_arrange as arrange;
use rslicer_config::enums::{Kinematics, PrintSequence};
use rslicer_config::{DynamicConfig, Layers, Lookup, keys, queries};
use rslicer_geometry::glam::{DAffine3, DVec2, DVec3};
use rslicer_geometry::{Aabb, AreaOps, Moments, MultiPolygon, Point, Polygon, convex_hull};
use rslicer_mesh::project;
use rslicer_model::{BuildVolume, Document, Instance, Object, Outline, PlateId, Reach, SequentialClearance};

use crate::{guard, hinted};

/// Room to the edge of the plate, in mm.
const EDGE_MARGIN: f64 = 1.0;

/// Adds objects to a project. `positions` say where the middle of each goes, or else a single one goes to the middle of
/// the plate, and several are arranged on as many plates as they need, `room` mm further apart than seems necessary.
pub fn place(
    document: &mut Document,
    objects: Vec<Object>,
    config: &DynamicConfig,
    positions: &[DVec2],
    room: f64,
) -> Result<()> {
    let volume = BuildVolume::of(config);
    let copies: Vec<(usize, DAffine3)> = objects.iter().enumerate().flat_map(copies).collect();
    if !positions.is_empty() {
        if positions.len() != copies.len() {
            bail!("there are {} models, but {} positions", copies.len(), positions.len());
        }
        let first = first_plate(document)?;
        let at = |(&(index, own), position): (&(usize, DAffine3), &DVec2)| {
            (index, first, DAffine3::from_translation(position.extend(0.0)) * own)
        };
        add(document, objects, copies.iter().zip(positions).map(at).collect());
        return Ok(());
    }
    let mut turns = Vec::with_capacity(copies.len());
    for (index, own) in &copies {
        turns.push(turn(&objects[*index], own, config)?);
    }
    if let ([_], [turn]) = (&copies[..], &turns[..]) {
        let first = first_plate(document)?;
        let center = best_place(&volume, config) - objects[0].footprint_center(turn);
        add(document, objects, vec![(0, first, DAffine3::from_translation(center.extend(0.0)) * *turn)]);
        return Ok(());
    }
    // TODO: keep clear of the prime tower once `rslicer-plan` tells its size.
    let items = copies
        .iter()
        .zip(&turns)
        .map(|((index, _), turn)| item(&objects[*index], turn, config, room))
        .collect::<Result<Vec<_>>>()?;
    let plate = plate(&volume);
    let options = options(config);
    let placed = arrange::arrange(&[], Some(&plate), items.len(), &items, &options, guard::monitor())?;
    if let Some((index, reason)) = placed.left_over().next() {
        let reason = match reason {
            arrange::Reason::Empty => "has no volume",
            arrange::Reason::TooHigh => "is too high for the printer",
            arrange::Reason::TooLarge => "is too large for the plate",
            arrange::Reason::NoRoom => "does not fit on a plate",
        };
        return Err(hinted(
            anyhow!("{} {reason}", objects[copies[index].0].name),
            "`rslicer info` shows sizes",
        ));
    }
    // Objects print in the order of the document, which matters if that is one after the other.
    let mut placements = Vec::with_capacity(copies.len());
    for (index, order) in placed.print_order.iter().enumerate() {
        let plate = match document.plates.iter().nth(index) {
            Some(plate) => plate.id,
            None => document.add_plate(),
        };
        for part in order {
            let arrange::Part::Item(item) = part else { continue };
            if let Ok(placement) = placed.placements[*item] {
                let offset = (Point::ZERO + placement.pose.offset).to_mm();
                let mut transform = turns[*item];
                transform.translation += offset.extend(0.0);
                placements.push((copies[*item].0, plate, transform));
            }
        }
    }
    add(document, objects, placements);
    Ok(())
}

/// How an object is turned and scaled in each of its copies that are to be printed. Most formats have none, which makes one.
fn copies((index, object): (usize, &Object)) -> impl Iterator<Item = (usize, DAffine3)> {
    let own = object.instances.iter().filter(|copy| copy.printable);
    let own = own.map(|copy| DAffine3 { translation: DVec3::ZERO, ..copy.transform });
    let single = object.instances.is_empty().then_some(DAffine3::IDENTITY);
    own.chain(single).map(move |transform| (index, transform))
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
    area.min + area.size() * config.get_or_default(keys::BED_BEST_OBJECT_POSITION)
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
fn turn(object: &Object, own: &DAffine3, config: &DynamicConfig) -> Result<DAffine3> {
    if config.get_or_default(keys::MOTION_KINEMATICS) != Kinematics::I3 {
        return Ok(*own);
    }
    let area = outline(object, own)?;
    let points = area.iter().flat_map(|e| e.contour().iter().copied()).collect::<Vec<_>>();
    let hull = convex_hull(points);
    let angle = Moments::of_ring(&hull).covariance().map_or(0.0, |(xx, yy, xy)| {
        let ratio = xx.min(yy) / xx.max(yy);
        // Too round to have a direction.
        if ratio > 0.66 { 0.0 } else { FRAC_PI_2 - (2.0 * xy).atan2(xx - yy) / 2.0 }
    });
    let is_upright = angle.abs() < 0.01 || (angle.abs() - PI).abs() < 0.01;
    Ok(if is_upright { *own } else { DAffine3::from_rotation_z(angle) * *own })
}

/// Puts copies of objects on plates. The objects get the order in which they come first.
fn add(document: &mut Document, objects: Vec<Object>, placements: Vec<(usize, PlateId, DAffine3)>) {
    let mut placed: Vec<Object> = Vec::with_capacity(objects.len());
    let mut objects: Vec<Result<Object, usize>> = objects.into_iter().map(Ok).collect();
    for (index, plate, mut transform) in placements {
        let target = match std::mem::replace(&mut objects[index], Err(placed.len())) {
            Ok(mut object) => {
                object.instances = Default::default();
                placed.push(object);
                placed.len() - 1
            }
            Err(target) => target,
        };
        objects[index] = Err(target);
        placed[target].rest(&mut transform);
        placed[target].instances.push(Instance::new(plate, transform));
    }
    for object in placed {
        document.insert(object);
    }
}

/// The object as seen from above.
fn outline(object: &Object, by: &DAffine3) -> Result<MultiPolygon> {
    let mut outline = MultiPolygon::default();
    for part in object.solids() {
        let [up, down] = project(part.mesh.mesh(), &(*by * part.transform), guard::monitor())?;
        outline = outline.union(&up).union(&down);
    }
    Ok(outline)
}

fn item(object: &Object, turn: &DAffine3, config: &DynamicConfig, room: f64) -> Result<arrange::Item> {
    let outline = outline(object, turn)?;
    let size = object.bounds(turn).size();
    let reach = Reach::expected(&Layers(&[&object.settings, config]), size);
    Ok(arrange::Item {
        outline,
        height: size.z,
        reach: reach.base + room,
        high_reach: reach.tall,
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
    let by_object = (config.get_or_default(keys::SEQUENCE_MODE) == PrintSequence::ByObject).then(|| {
        let room = SequentialClearance::of(config, skirt);
        arrange::Clearance {
            radius: room.distance(false),
            nozzle_radius: room.distance(true),
            nozzle_height: room.nozzle,
            rod_height: room.rod,
            rod_distance: 0.5 * room.distance(false),
            lid_height: room.lid,
        }
    });
    let height = config.get_or_default(keys::BED_PRINTABLE_HEIGHT);
    let center = config.get_or_default(keys::BED_BEST_OBJECT_POSITION);
    arrange::Options {
        skirt,
        by_object,
        center,
        max_height: if height > 0.0 { height } else { f64::INFINITY },
        ..arrange::Options::default()
    }
}
