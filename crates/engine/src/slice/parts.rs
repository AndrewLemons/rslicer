//! Slices the parts of an object and divides the slices among its regions.

use std::collections::BTreeMap;
use std::ops::Range;

use rslicer_config::enums::SlicingMode;
use rslicer_geometry::{AreaOps, EPSILON, EPSILON_MM, MultiPolygon, Rect};
use rslicer_mesh::{SliceMode, SliceParams};
use rslicer_print::{ObjectContext, SliceError};

use super::{Phases, Regions, append, failed};
use crate::plate::PrintObject;
use crate::regions::{Member, RangeRegions};
use rslicer_model::PartKind;

/// Points off the outline by less than this are left out, in mm. Too small to see, and it makes slicing detailed models
/// much faster.
const RESOLUTION: f64 = 0.0025;

/// Areas of an object, one for each layer and region. Empty ones need 50 bytes too, in every step that has them.
const MAX_AREAS: usize = 1 << 22;

/// The areas of each region on each layer.
// Orca: PrintObjectSlice.cpp::slice_volumes_inner, slices_to_regions
pub fn slice_regions(
    phases: &Phases,
    context: &ObjectContext,
    object: &PrintObject,
) -> Result<Vec<Regions>, SliceError> {
    let plan = &object.regions;
    let layers = context.plan.layers();
    let zs: Vec<f32> = layers.iter().map(|l| l.slice_z as f32).collect();
    if zs.len().saturating_mul(context.regions.len()) > MAX_AREAS {
        return Err(failed(None, "it has too many layers for so many different settings"));
    }
    // Many small parts are on few layers each, so each layer only knows its own.
    let mut layer_parts: Vec<BTreeMap<usize, MultiPolygon>> = vec![BTreeMap::new(); zs.len()];

    // The layers that lie in each range, and the ranges of each part.
    let mut layers_of: Vec<Range<usize>> = Vec::with_capacity(plan.ranges.len());
    let mut ranges_of: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut first = 0;
    for (i, range) in plan.ranges.iter().enumerate() {
        let is_in_range = |z: &f32| std::ptr::eq(plan.range_at(f64::from(*z)), range);
        let count = zs[first..].iter().take_while(|z| is_in_range(z)).count();
        layers_of.push(first..first + count);
        first += count;
        for member in &range.members {
            let ranges = ranges_of.entry(member.part).or_default();
            if ranges.last() != Some(&i) {
                ranges.push(i);
            }
        }
    }
    for (step, (&part, ranges)) in ranges_of.iter().enumerate() {
        let wanted: Vec<usize> = ranges.iter().flat_map(|range| layers_of[*range].clone()).collect();
        let part_zs: Vec<f32> = wanted.iter().map(|layer| zs[*layer]).collect();
        let mut params = slice_params(context);
        params.transform = object.part_transform(part);
        if context.print.spiral.spiral_mode && object.object.parts[part].kind == PartKind::Solid {
            let first = plan.ranges.iter().flat_map(|r| &r.members).find(|m| m.part == part);
            let shells = &context.region(first.and_then(|m| m.region).unwrap_or_default()).shells;
            let layers = usize::try_from(shells.bottom_shell_layers).unwrap_or(0);
            // The solid bottom of a vase needs its holes.
            let thick =
                part_zs.partition_point(|z| f64::from(*z) < shells.bottom_shell_thickness - EPSILON_MM);
            params.first_layers = Some((layers.max(thick), params.mode));
            params.mode = SliceMode::LargestContour;
        }
        let percent = 60 * step / ranges_of.len()..60 * (step + 1) / ranges_of.len();
        let mesh = &object.object.parts[part].mesh;
        let slices = phases.mesh(percent, |monitor| rslicer_mesh::slice(mesh, &part_zs, &params, monitor))?;
        for (layer, slice) in wanted.into_iter().zip(slices).filter(|(_, slice)| !slice.is_empty()) {
            layer_parts[layer].insert(part, slice);
        }
    }

    phases.layers(60..70, layer_parts, |layer, parts| {
        let range = plan.range_at(context.plan[layer].slice_z);
        Ok(divide(range, parts, context.regions.len()))
    })
}

fn slice_params(context: &ObjectContext) -> SliceParams {
    let slicing = &context.config.slicing;
    SliceParams {
        mode: match slicing.slicing_mode {
            SlicingMode::Regular => SliceMode::Regular,
            SlicingMode::EvenOdd => SliceMode::EvenOdd,
            SlicingMode::CloseHoles => SliceMode::CloseHoles,
        },
        closing_radius: slicing.slice_closing_radius,
        resolution: if context.print.output.resolution <= 0.001 { 0.0 } else { RESOLUTION },
        ..SliceParams::default()
    }
}

/// Divides the slices of the parts, by index, among the regions.
fn divide(range: &RangeRegions, mut parts: BTreeMap<usize, MultiPolygon>, region_count: usize) -> Regions {
    let mut regions = vec![MultiPolygon::new(); region_count];
    // Those that are not on this layer do nothing, nor do modifiers of them.
    let mut place: Vec<Option<usize>> = Vec::with_capacity(range.members.len());
    let mut members: Vec<Member> = Vec::new();
    for member in &range.members {
        let parent = member.parent.map(|parent| place[parent]);
        let is_here = parts.contains_key(&member.part) && parent != Some(None);
        place.push(is_here.then_some(members.len()));
        if is_here {
            members.push(Member { parent: parent.flatten(), ..member.clone() });
        }
    }
    let bounds: Vec<Rect> = members.iter().map(|m| parts[&m.part].bounds()).collect();
    let meets = |i: usize, j: usize| bounds[i].intersects(bounds[j]);
    let overlaps = (1..members.len()).any(|j| (0..j).any(|i| members[i].region.is_some() && meets(i, j)));
    if !overlaps {
        for Member { part, kind, region, .. } in &members {
            if let (PartKind::Solid, Some(region), Some(area)) = (kind, region, parts.remove(part)) {
                append(&mut regions[region.index()], area);
            }
        }
        return regions;
    }

    let mut areas: Vec<MultiPolygon> = Vec::with_capacity(members.len());
    for (i, member) in members.iter().enumerate() {
        let source = &parts[&member.part];
        if let Some(parent) = member.parent {
            if areas[parent].is_empty() {
                areas.push(MultiPolygon::new());
                continue;
            }
            areas.push(areas[parent].intersection(source));
            areas[parent] = areas[parent].difference(source);
        } else {
            for j in (0..i).filter(|j| members[*j].region.is_some() && meets(*j, i)) {
                if !areas[j].is_empty() {
                    areas[j] = areas[j].difference(source);
                }
            }
            areas.push(source.clone());
        }
    }
    let mut pieces = vec![0; region_count];
    for (member, area) in members.iter().zip(areas) {
        if let Some(region) = member.region.filter(|_| !area.is_empty()) {
            pieces[region.index()] += 1;
            append(&mut regions[region.index()], area);
        }
    }
    for (region, _) in regions.iter_mut().zip(pieces).filter(|(_, pieces)| *pieces > 1) {
        *region = region.closed(EPSILON.into());
    }
    regions
}

#[cfg(test)]
mod tests {
    use rslicer_geometry::{ExPolygon, Point, Polygon, UNITS_PER_MM};
    use rslicer_print::RegionId;

    use super::*;

    fn square(x: f64, size: f64) -> MultiPolygon {
        let corner = |x: f64, y: f64| Point::new((x * UNITS_PER_MM) as i32, (y * UNITS_PER_MM) as i32);
        let corners = vec![corner(x, 0.0), corner(x + size, 0.0), corner(x + size, size), corner(x, size)];
        ExPolygon::new(Polygon::new(corners)).into()
    }

    fn member(part: usize, kind: PartKind, parent: Option<usize>, region: Option<u16>) -> Member {
        Member { part, kind, parent, region: region.map(RegionId) }
    }

    fn areas(members: Vec<Member>, parts: Vec<MultiPolygon>, regions: usize) -> Vec<f64> {
        let range = RangeRegions { from: 0.0, to: 1.0, members };
        let mm2 = UNITS_PER_MM * UNITS_PER_MM;
        let parts = parts.into_iter().enumerate().collect();
        divide(&range, parts, regions).iter().map(|r| (r.area() / mm2 * 1000.0).round() / 1000.0).collect()
    }

    #[test]
    fn later_parts_take_the_room_of_earlier_ones() {
        use PartKind::*;
        let members = vec![member(0, Solid, None, Some(0)), member(1, Solid, None, Some(1))];
        assert_eq!(areas(members, vec![square(0.0, 10.0), square(5.0, 10.0)], 2), [50.0, 100.0]);
    }

    #[test]
    fn negative_volumes_only_cut_parts_before_them() {
        use PartKind::*;
        let members = vec![
            member(0, Solid, None, Some(0)),
            member(1, Negative, None, None),
            member(2, Solid, None, Some(0)),
        ];
        let parts = vec![square(0.0, 10.0), square(5.0, 10.0), square(5.0, 5.0)];
        assert_eq!(areas(members, parts, 1), [75.0]);
    }

    #[test]
    fn modifiers_stay_within_what_they_modify() {
        use PartKind::*;
        // The modifier covers two parts with different settings and sticks out.
        let members = vec![
            member(0, Solid, None, Some(0)),
            member(1, Solid, None, Some(1)),
            member(2, Modifier, Some(1), Some(2)),
            member(2, Modifier, Some(0), Some(3)),
        ];
        let parts = vec![square(0.0, 10.0), square(10.0, 10.0), square(5.0, 10.0)];
        assert_eq!(areas(members, parts, 4), [50.0, 50.0, 50.0, 50.0]);
    }

    #[test]
    fn parts_apart_are_not_touched() {
        use PartKind::*;
        let members = vec![member(0, Solid, None, Some(0)), member(1, Modifier, Some(0), Some(1))];
        assert_eq!(areas(members, vec![square(0.0, 10.0), square(20.0, 10.0)], 2), [100.0, 0.0]);
    }
}
