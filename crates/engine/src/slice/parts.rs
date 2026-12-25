//! Slices the parts of an object and divides the slices among its regions.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use rslicer_config::enums::SlicingMode;
use rslicer_geometry::{AreaOps, EPSILON, EPSILON_MM, MultiPolygon, RectIndex, merge_all};
use rslicer_mesh::{MAX_CROSSINGS, SliceMode, SliceParams};
use rslicer_print::{ObjectContext, SliceError};

use super::{Phases, Regions, append, failed, least_memory};
use crate::plate::PrintObject;
use crate::regions::{Member, RangeRegions};
use rslicer_model::PartKind;

/// Points off the outline by less than this are left out, in mm. Too small to see, and it makes slicing detailed models
/// much faster.
const RESOLUTION: f64 = 0.0025;

/// Areas of an object, one for each layer and region. Empty ones need 50 bytes too, in every step that has them.
const MAX_AREAS: usize = 1 << 22;

/// Objects with fewer layers are cut at once, as they are soon done.
const FEW_LAYERS: usize = 200;
/// One of so many layers is cut before the others.
const SAMPLE: usize = 16;

/// Pairs of parts with different settings that overlap on one layer. Each has to be cut out of the other.
const MAX_OVERLAPS: usize = 1 << 22;

/// The areas of each region on each layer.
// Orca: PrintObjectSlice.cpp::slice_volumes_inner, slices_to_regions
pub fn slice_regions(
    phases: &Phases,
    context: &ObjectContext,
    object: &PrintObject,
    foresee: &(dyn Fn(u64) + Sync),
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
    // Otherwise much of a part may not be printed.
    let is_simple = object.object.parts.iter().all(|part| part.kind != PartKind::Negative);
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
        let cut = |percent, zs: &[f32]| {
            phases.mesh(percent, |monitor| rslicer_mesh::slice(mesh, zs, &params, monitor))
        };
        let slices = if part_zs.len() < FEW_LAYERS || params.first_layers.is_some() {
            cut(percent, &part_zs)?
        } else {
            // Some layers tell early what all of them are going to need.
            let is_sample = |i: usize| i % SAMPLE == SAMPLE / 2;
            let of = |wanted: bool| {
                let some = part_zs.iter().enumerate().filter(move |(i, _)| is_sample(*i) == wanted);
                some.map(|(_, z)| *z).collect::<Vec<_>>()
            };
            let sample = cut(percent.start..percent.start, &of(true))?;
            if is_simple && object.object.parts[part].kind == PartKind::Solid {
                foresee(least_memory(sample.iter()) * SAMPLE as u64);
                phases.job.check()?;
            }
            let (mut sample, mut rest) = (sample.into_iter(), cut(percent, &of(false))?.into_iter());
            let next = |i| if is_sample(i) { sample.next() } else { rest.next() };
            (0..part_zs.len()).map_while(next).collect()
        };
        for (layer, slice) in wanted.into_iter().zip(slices).filter(|(_, slice)| !slice.is_empty()) {
            layer_parts[layer].insert(part, slice);
        }
    }

    phases.layers(60..70, layer_parts, |layer, parts| {
        let range = plan.range_at(context.plan[layer].slice_z);
        divide(range, parts, context.regions.len())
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
fn divide(
    range: &RangeRegions,
    mut parts: BTreeMap<usize, MultiPolygon>,
    region_count: usize,
) -> Result<Regions, SliceError> {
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
    let boxes = RectIndex::new(members.iter().map(|m| parts[&m.part].bounds()).collect());
    let earlier = |i: usize| {
        let near = boxes.near(boxes.boxes()[i]).into_iter();
        near.take_while(move |j| *j < i).filter(|j| members[*j].region.is_some())
    };
    if !(1..members.len()).any(|i| earlier(i).next().is_some()) {
        for Member { part, kind, region, .. } in &members {
            if let (PartKind::Solid, Some(region), Some(area)) = (kind, region, parts.remove(part)) {
                append(&mut regions[region.index()], area);
            }
        }
        return Ok(regions);
    }

    // What has to be taken out of each area is collected and taken out at once.
    let mut areas: Vec<MultiPolygon> = members.iter().map(|_| MultiPolygon::new()).collect();
    let mut cuts: Vec<Vec<&MultiPolygon>> = vec![Vec::new(); members.len()];
    let mut overlaps = 0;
    let is_modified: BTreeSet<usize> = members.iter().filter_map(|m| m.parent).collect();
    let mut pieces = vec![0; region_count];
    let mut i = 0;
    while i < members.len() {
        let member = &members[i];
        let source = &parts[&member.part];
        if let Some(parent) = member.parent {
            areas[i] = settled(&mut areas[parent], &mut cuts[parent])?.intersection(source);
            cuts[parent].push(source);
            i += 1;
            continue;
        }
        // Parts that follow each other and are printed alike count as one. Many models consist of nothing else.
        let is_alike = |j: usize| {
            let other = &members[j];
            other.parent.is_none() && other.region == member.region && !is_modified.contains(&j)
        };
        let mut end = i + 1;
        if member.region.is_some() && is_alike(i) {
            end += (end..members.len()).take_while(|j| is_alike(*j)).count();
        }
        for k in (i..end).filter(|_| i > 0) {
            for j in earlier(k).take_while(|j| *j < i) {
                overlaps += 1;
                cuts[j].push(&parts[&members[k].part]);
            }
        }
        if overlaps > MAX_OVERLAPS {
            return Err(failed(None, "too many of its parts overlap each other"));
        }
        areas[i] = if end - i > 1 {
            let run: Vec<&MultiPolygon> = members[i..end].iter().map(|m| &parts[&m.part]).collect();
            if let Some(region) = member.region {
                // Counts as several, which closes the gaps between them.
                pieces[region.index()] += 1;
            }
            merged(&run)?
        } else {
            source.clone()
        };
        i = end;
    }
    for ((member, mut area), mut cuts) in members.iter().zip(areas).zip(cuts) {
        let Some(region) = member.region else { continue };
        settled(&mut area, &mut cuts)?;
        if !area.is_empty() {
            pieces[region.index()] += 1;
            append(&mut regions[region.index()], area);
        }
    }
    for (region, _) in regions.iter_mut().zip(pieces).filter(|(_, pieces)| *pieces > 1) {
        *region = region.closed(EPSILON.into());
    }
    Ok(regions)
}

/// Takes what is left to cut out of an area.
fn settled<'a>(
    area: &'a mut MultiPolygon,
    cuts: &mut Vec<&MultiPolygon>,
) -> Result<&'a MultiPolygon, SliceError> {
    if !area.is_empty() && !cuts.is_empty() {
        *area = match cuts[..] {
            [cut] => area.difference(cut),
            _ => area.difference(&merged(cuts)?),
        };
    }
    cuts.clear();
    Ok(area)
}

fn merged(areas: &[&MultiPolygon]) -> Result<MultiPolygon, SliceError> {
    merge_all(areas, MAX_CROSSINGS)
        .ok_or_else(|| failed(None, "the outlines of its parts cross each other too often"))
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
        divide(&range, parts, regions)
            .unwrap()
            .iter()
            .map(|r| (r.area() / mm2 * 1000.0).round() / 1000.0)
            .collect()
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
