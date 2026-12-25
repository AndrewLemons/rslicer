//! Expands tops, bottoms and bridges into the infill around them, where they find support, and turns bridges the right way.

use std::collections::BTreeMap;

use rslicer_config::Step;
use rslicer_geometry::{
    AreaIndex, AreaOps, EPSILON, Expansion, ExpansionSteps, Keep, MultiPolygon, Polyline, RectIndex,
    UNITS_PER_MM, WaveSeed, bridging_direction_over, merge_expansions, mm_to_units_f64, propagate,
    wave_seeds,
};
use rslicer_print::{Job, ObjectContext, RegionId, SliceError, Surface, SurfaceKind};

use super::areas::{Areas, LineTable, Lines, State, append};
use SurfaceKind::{Bottom, BottomBridge, Internal, InternalSolid, Top};

// Orca: LayerRegion.cpp::process_external_surfaces
pub(super) fn expand_external(
    job: &Job,
    object: &ObjectContext,
    lines: &LineTable,
    rotation: f64,
    fill: &State,
) -> Result<State, SliceError> {
    job.par_layers(Step::Shells, fill.len(), |layer| {
        let thickness = object.plan[layer].height as f32;
        let expand = |region: RegionId| {
            expand_region(
                object,
                region,
                lines.get(layer, region),
                rotation,
                thickness,
                &fill[layer][region.index()],
            )
        };
        Ok(object.region_ids().map(expand).collect())
    })
}

/// An area that surfaces can expand into.
struct Zone {
    area: MultiPolygon,
    steps: ExpansionSteps,
}

fn expand_region(
    object: &ObjectContext,
    region: RegionId,
    lines: &Lines,
    rotation: f64,
    thickness: f32,
    fill: &Areas,
) -> Areas {
    let config = object.region(region);
    // Solid infill can be replaced by another right up to the wall. Sparse infill should not be lost for a mere anchor.
    let (far, near) = match config.walls.wall_loops {
        ..=0 => (f64::from(EPSILON), f64::from(EPSILON)),
        walls => {
            let walls = f64::from(walls - 1) * lines.inner.spacing();
            let shell = 0.5 * lines.outer.width() + lines.outer.spacing() + walls;
            (mm_to_units_f64(shell), mm_to_units_f64(lines.inner.spacing()))
        }
    };
    let steps = |distance| ExpansionSteps::new(distance, mm_to_units_f64(0.1), 5);
    let far = steps(far * std::f64::consts::SQRT_2);
    let closing = 0.55 * 0.65 * 1.05 * mm_to_units_f64(lines.solid.spacing());

    let zone = |kind, steps| Zone { area: fill.of(kind).merged(), steps };
    let mut zones = vec![zone(InternalSolid, far), zone(Internal, steps(near)), zone(Top, far)];
    let mut out = Areas::default();

    // Bridges first: they need their anchors most.
    let shells = &config.shells;
    let own_angle = Some(shells.bridge_angle.to_radians()).filter(|&a| a > 0.0);
    let align = if config.infill.align_infill_direction_to_model { rotation } else { 0.0 };
    let bridge =
        |angle: f64| Surface { bridge_angle: Some(angle as f32), ..Surface::new(BottomBridge, thickness) };
    match own_angle {
        Some(angle) if !shells.relative_bridge_angle => {
            let area = expand_into(fill.of(BottomBridge), &mut zones, closing);
            out.special.push((bridge(angle + align), area));
        }
        _ => {
            for (angle, area) in expand_bridges(fill.of(BottomBridge), &mut zones, closing) {
                out.special.push((bridge(angle + own_angle.unwrap_or(0.0)), area));
            }
        }
    }
    let top = zones.pop().expect("tops are the last zone").area;
    out.set(Bottom, expand_into(fill.of(Bottom), &mut zones, closing));
    out.set(Top, expand_into(&top, &mut zones, closing));

    let [solid, sparse] = [0, 1].map(|i| std::mem::take(&mut zones[i].area));
    if object.print.spiral.spiral_mode || config.infill.sparse_infill_density.0 <= 0.0 {
        out.set(InternalSolid, solid);
        out.set(Internal, sparse);
        return out;
    }
    let min_area = shells.minimum_sparse_infill_area * UNITS_PER_MM * UNITS_PER_MM;
    let (small, large): (Vec<_>, Vec<_>) = sparse.iter().partition(|area| area.area() <= min_area);
    out.set(InternalSolid, if small.is_empty() { solid } else { solid.union(&small) });
    out.set(Internal, large.into_iter().collect());
    out
}

/// Expands areas into the zones, and takes from the zones what they gained.
// Orca: LayerRegion.cpp::expand_merge_surfaces
fn expand_into(area: &MultiPolygon, zones: &mut [Zone], closing: f64) -> MultiPolygon {
    if area.is_empty() {
        return MultiPolygon::new();
    }
    let mut expansions = Vec::new();
    let mut entered = Vec::new();
    for zone in &*zones {
        let grown = rslicer_geometry::expand(area, &zone.area, zone.steps);
        entered.push(!grown.is_empty());
        expansions.extend(grown);
    }
    let out = merge_expansions(area, &expansions).closed(closing);
    for (zone, _) in zones.iter_mut().zip(entered).filter(|(_, entered)| *entered) {
        zone.area = zone.area.difference(&out);
    }
    out
}

/// Expands bridges into the zones. Those that meet there become one, in the direction that suits the first of them.
// Orca: LayerRegion.cpp::expand_bridges_detect_orientations
fn expand_bridges(bridges: &MultiPolygon, zones: &mut [Zone], closing: f64) -> Vec<(f64, MultiPolygon)> {
    if bridges.is_empty() {
        return Vec::new();
    }
    let mut seeds: Vec<(usize, Vec<WaveSeed>)> = Vec::new();
    let mut expansions: Vec<(usize, Expansion)> = Vec::new();
    for (i, zone) in zones.iter().enumerate() {
        let found = wave_seeds(bridges, &zone.area, zone.steps.push);
        expansions.extend(propagate(&found, &zone.area, zone.steps).into_iter().map(|e| (i, e)));
        seeds.push((i, found));
    }

    let mut groups = Groups::new(bridges.len());
    let boxes = RectIndex::new(expansions.iter().map(|(_, e)| e.area.bounds()).collect());
    for (a, (zone, first)) in expansions.iter().enumerate() {
        for (other_zone, second) in
            boxes.near(boxes.boxes()[a]).into_iter().filter(|&b| b > a).map(|b| &expansions[b])
        {
            if (zone, first.boundary) == (other_zone, second.boundary)
                && first.source != second.source
                && first.area.overlaps(&second.area)
            {
                groups.join(first.source, second.source);
            }
        }
    }

    let mut members: Vec<Vec<usize>> = vec![Vec::new(); bridges.len()];
    (0..bridges.len()).for_each(|i| members[groups.find(i)].push(i));
    let mut grown: Vec<Vec<&MultiPolygon>> = vec![Vec::new(); bridges.len()];
    expansions.iter().for_each(|(_, e)| grown[e.source].push(&e.area));
    // The areas in each zone that the outline of each bridge touches.
    let mut touched: Vec<Vec<(usize, usize)>> = vec![Vec::new(); bridges.len()];
    for (zone, seeds) in &seeds {
        for seed in seeds {
            let place = (*zone, seed.boundary);
            if touched[seed.source].last() != Some(&place) {
                touched[seed.source].push(place);
            }
        }
    }

    let mut indexes: BTreeMap<(usize, usize), AreaIndex> = BTreeMap::new();
    let mut out = Vec::new();
    for (first, bridge) in bridges.iter().enumerate().filter(|&(i, _)| groups.find(i) == i) {
        let mut anchors = MultiPolygon::new();
        for &(zone, i) in &touched[first] {
            let area = || AreaIndex::new(zones[zone].area.get(i).into_iter().collect());
            anchors.extend(indexes.entry((zone, i)).or_insert_with(area).near(bridge.bounds(), 0.0).iter());
        }
        // The outline that rests on nothing gives the direction.
        let slack = anchors.offset(f64::from(EPSILON));
        let outlines: Vec<Polyline> = bridge.rings().map(|r| r.open_at(0)).collect();
        let floating = slack.clip_paths(outlines.iter().map(|p| &**p), Keep::Outside);
        let whole: MultiPolygon = std::iter::once(bridge).collect();
        let angle = bridging_direction_over(&floating, &whole).angle;

        let mut area = MultiPolygon::new();
        for &i in &members[first] {
            area.extend(bridges.get(i));
            grown[i].iter().for_each(|e| append(&mut area, e));
        }
        out.push((angle, area.closed(closing)));
    }
    for (i, zone) in zones.iter_mut().enumerate() {
        if expansions.iter().any(|(z, _)| *z == i) {
            zone.area = zone.area.difference(&out.iter().map(|(_, area)| area).collect::<Vec<_>>());
        }
    }
    out
}

/// Disjoint sets, each named after its lowest member.
struct Groups(Vec<usize>);

impl Groups {
    fn new(count: usize) -> Self {
        Self((0..count).collect())
    }

    fn find(&self, mut i: usize) -> usize {
        while self.0[i] != i {
            i = self.0[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b)] = a.min(b);
    }
}
