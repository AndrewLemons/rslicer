//! Solid layers under tops and over bottoms, and those asked for by number.

use rayon::prelude::*;
use rslicer_config::Step;
use rslicer_config::enums::VerticalShells;
use rslicer_geometry::{AreaOps, EPSILON_MM, MultiPolygon, mm_to_units_f64};
use rslicer_print::{Job, LayerId, Layered, ObjectContext, RegionId, SliceError, SurfaceKind};

use super::areas::{LineTable, State, append, opened_sharp};
use SurfaceKind::{Bottom, BottomBridge, Internal, InternalSolid, Top};

/// The kinds that get a shell on the layers behind them.
const EXPOSED: [SurfaceKind; 3] = [Top, Bottom, BottomBridge];

/// Solid infill that an exposed area asks for on a layer nearby.
struct Shell {
    layer: LayerId,
    region: RegionId,
    area: MultiPolygon,
}

/// Where a region of a layer can have shells: its sparse and solid infill together.
///
/// Shells turn the one into the other, so this stays the same however many are added, and all can be found at once.
#[derive(Default)]
struct Room {
    exact: MultiPolygon,
    /// Without the gaps that rounding leaves to neighbors, see [`AreaOps::snug`].
    snug: MultiPolygon,
}

// Orca: PrintObject.cpp::discover_horizontal_shells
pub(super) fn horizontal_shells(
    job: &Job,
    object: &ObjectContext,
    lines: &LineTable,
    exposed: &State,
    fill: &mut State,
) -> Result<(), SliceError> {
    let projects = |region: RegionId| object.region(region).shell.vertical_thickness != VerticalShells::All;
    if object.region_ids().any(projects) {
        let found = {
            let shells = Shells { object, lines, exposed, rooms: rooms(job, object, fill, projects)? };
            job.par_layers(Step::Shells, fill.len(), |layer| {
                let mut out = Vec::new();
                for region in object.region_ids().filter(|&region| projects(region)) {
                    EXPOSED.into_iter().for_each(|kind| shells.follow(layer, region, kind, &mut out));
                }
                Ok(out)
            })?
        };
        *fill = add(job, std::mem::take(fill), found)?;
    }
    for region in object.region_ids() {
        let extra = LayerPattern::parse(&object.region(region).solid_infill.extra_layers);
        for layer in (0..fill.len()).map(LayerId::from_index).filter(|&layer| extra.contains(layer)) {
            fill[layer][region.index()].convert(Internal, InternalSolid);
        }
    }
    Ok(())
}

fn rooms(
    job: &Job,
    object: &ObjectContext,
    fill: &State,
    wanted: impl Fn(RegionId) -> bool + Sync,
) -> Result<Layered<Vec<Room>>, SliceError> {
    job.par_layers(Step::Shells, fill.len(), |layer| {
        let room = |region: RegionId| {
            if !wanted(region) {
                return Room::default();
            }
            let areas = &fill[layer][region.index()];
            let both = (areas.of(Internal), areas.of(InternalSolid));
            Room { exact: both.merged(), snug: both.snug() }
        };
        Ok(object.region_ids().map(room).collect())
    })
}

/// Turns the shells of each layer into solid infill.
fn add(job: &Job, fill: State, found: Layered<Vec<Shell>>) -> Result<State, SliceError> {
    let mut shells: Layered<Vec<Shell>> = (0..fill.len()).map(|_| Vec::new()).collect();
    for shell in found.into_vec().into_iter().flatten() {
        shells[shell.layer].push(shell);
    }
    let layers = fill.into_vec().into_par_iter().zip(shells.into_vec()).map(|(mut regions, shells)| {
        job.check()?;
        for (region, areas) in regions.iter_mut().enumerate() {
            let own = shells.iter().filter(|shell| shell.region.index() == region);
            let mut solid = MultiPolygon::new();
            own.for_each(|shell| append(&mut solid, &shell.area));
            if solid.is_empty() {
                continue;
            }
            let solid = (&solid, areas.of(InternalSolid)).merged();
            let internal = areas.of(Internal).difference(&solid.snug());
            for kind in EXPOSED {
                let rest = areas.of(kind).difference(&(&solid, &internal));
                areas.set(kind, rest);
            }
            areas.set(Internal, internal);
            areas.set(InternalSolid, solid);
        }
        Ok(regions)
    });
    layers.collect::<Result<Vec<_>, SliceError>>().map(Layered::from)
}

struct Shells<'a> {
    object: &'a ObjectContext,
    lines: &'a LineTable,
    exposed: &'a State,
    rooms: Layered<Vec<Room>>,
}

impl Shells<'_> {
    /// Copies the exposed areas of one kind to the layers within the thickness of the shell.
    fn follow(&self, layer: LayerId, region: RegionId, kind: SurfaceKind, out: &mut Vec<Shell>) {
        let config = self.object.region(region);
        let plan = &self.object.plan;
        let (count, thickness) = match kind {
            Top => (config.top_shell.layers, config.top_shell.thickness),
            _ => (config.bottom_shell.layers, config.bottom_shell.thickness),
        };
        if count <= 0 {
            return;
        }
        let mut solid = self.exposed[layer][region.index()].of(kind).merged();
        if solid.is_empty() {
            return;
        }
        let mode = config.shell.vertical_thickness;
        let hollow = config.sparse_infill.density.0 == 0.0;
        let mut at = layer;
        loop {
            let next = if kind == Top { at.below() } else { Some(LayerId(at.0 + 1)) };
            let Some(next) = next.filter(|next| next.index() < plan.len()) else { return };
            at = next;
            let distance = match kind {
                Top => plan[layer].print_z - plan[at].print_z,
                _ => plan[at].bottom_z() - plan[layer].bottom_z(),
            };
            if at.0.abs_diff(layer.0) >= count as u32 && distance >= thickness - EPSILON_MM {
                return;
            }
            let room = &self.rooms[at][region.index()];
            let mut new = solid.intersection(&room.snug);
            if new.is_empty() {
                // Nothing to put a shell in. Further layers may only be reached through this one in the sparing modes.
                if hollow || matches!(mode, VerticalShells::CriticalOnly | VerticalShells::None) {
                    return;
                }
                continue;
            }

            // Drop what is narrower than walls: it hides behind them, or shows a slope that needs none.
            let factor = match mode {
                _ if hollow => 1.0,
                VerticalShells::None => 0.5,
                VerticalShells::CriticalOnly => 0.2,
                _ => 0.0,
            };
            if factor > 0.0 {
                let radius = factor * mm_to_units_f64(self.lines.get(at, region).outer.width());
                if let Some(wide) = without_narrow(&new, radius) {
                    if wide.is_empty() {
                        return;
                    }
                    solid = wide.clone();
                    new = wide;
                }
            }
            // Widen what is too narrow for solid infill, so that it has something to rest on.
            let widths = if mode == VerticalShells::None { 1.0 } else { 3.0 };
            let radius = widths * mm_to_units_f64(self.lines.get(layer, region).solid.width());
            let too_narrow = new.difference(&opened_sharp(&new, radius));
            if !too_narrow.is_empty() {
                append(&mut new, &too_narrow.offset(radius).intersection(&room.exact));
            }
            out.push(Shell { layer: at, region, area: new });
        }
    }
}

/// Without what is narrower than twice the radius, or `None` if nothing is.
fn without_narrow(area: &MultiPolygon, radius: f64) -> Option<MultiPolygon> {
    let wide = opened_sharp(area, radius);
    // Not the difference from the narrow parts: where the two round differently, that leaves specks all along the outline,
    // each of which would grow into a patch of solid infill.
    (!area.difference(&wide).is_empty()).then(|| area.intersection(&wide))
}

/// Which layers to make solid: `5` for every fifth, `5#2` for two layers every five, `1,7,9#3` for the layers 1, 7 and 9
/// to 11. Counts from 1.
// Orca: utils.cpp::check_layer_id_pattern
#[derive(Debug, PartialEq)]
enum LayerPattern {
    Every {
        interval: usize,
        count: usize,
    },
    /// First layer and number of layers.
    Runs(Vec<(usize, usize)>),
}

impl LayerPattern {
    fn parse(text: &str) -> Self {
        let text: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        let quote = ['"', '\''];
        let text = text.strip_prefix(quote).unwrap_or(&text);
        let text = text.strip_suffix(quote).unwrap_or(text);
        let entry = |text: &str| {
            let (first, count) = text.split_once('#').unwrap_or((text, ""));
            let count = if count.is_empty() { Some(1) } else { count.parse().ok() };
            Some((first.parse().ok().filter(|&n| n > 0)?, count?))
        };
        if text.contains(',') {
            return Self::Runs(text.split(',').filter_map(entry).collect());
        }
        match entry(text) {
            Some((interval, count)) => Self::Every { interval, count },
            None => Self::Runs(Vec::new()),
        }
    }

    fn contains(&self, layer: LayerId) -> bool {
        let n = layer.index() + 1;
        match self {
            Self::Every { interval, count } => n >= *interval && n % interval < *count,
            Self::Runs(runs) => runs.iter().any(|&(first, count)| (first..first + count).contains(&n)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use rslicer_geometry::glam::DVec2;
    use rslicer_geometry::{Point, Polygon, UNITS_PER_MM};

    use super::*;

    fn layers(pattern: &str) -> Vec<usize> {
        let pattern = LayerPattern::parse(pattern);
        (1..=12).filter(|&n| pattern.contains(LayerId::from_index(n - 1))).collect()
    }

    #[test]
    fn reads_layer_patterns() {
        assert_eq!(layers("5"), [5, 10]);
        assert_eq!(layers("5#1"), [5, 10]);
        assert_eq!(layers("5 # 2"), [5, 6, 10, 11]);
        assert_eq!(layers("\"1,7,9\""), [1, 7, 9]);
        assert_eq!(layers("1, x, 5#3"), [1, 5, 6, 7]);
        assert_eq!(layers("9,"), [9]);
        for nothing in ["", "0", "x", "5#0", "-3", ",", "0,"] {
            assert!(layers(nothing).is_empty(), "{nothing}");
        }
    }

    #[test]
    fn dropping_narrow_parts_leaves_no_specks() {
        // A ring that is wide enough at some of its corners and too narrow at others.
        let circle = |radius: f64| -> Polygon {
            let corner = |i: i32| DVec2::from_angle(f64::from(i) * TAU / 500.0) * radius * UNITS_PER_MM;
            Polygon::from((0..500).map(|i| Point::from_f64(corner(i))).collect::<Vec<_>>())
        };
        let ring = circle(7.0).difference(&circle(6.6));
        let radius = 0.2 * UNITS_PER_MM;
        let wide = without_narrow(&ring, radius).unwrap();
        let least = wide.iter().map(|part| part.area()).fold(f64::MAX, f64::min);
        assert!(
            wide.len() > 1 && least > 0.1 * UNITS_PER_MM.powi(2),
            "{} parts, the least {least}",
            wide.len()
        );
        assert!(without_narrow(&ring, 1.1 * radius).unwrap().is_empty());
        assert_eq!(without_narrow(&ring, 0.9 * radius), None);
    }
}
