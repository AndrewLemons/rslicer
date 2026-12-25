//! How wide a brim has to be: the taller and slimmer something is, and the more its material shrinks, the wider.

use std::collections::BTreeMap;

use rslicer_config::PrintConfig;
use rslicer_geometry::{AreaOps, MM_PER_UNIT, Moments, Rect, RectIndex};
use rslicer_print::{FlowRole, IslandId, IslandLayer, LayerId, ObjectContext};

use super::PlacedObject;

/// Islands of the first layer that belong together, and how high they grow in mm.
#[derive(Clone, Debug, PartialEq)]
pub struct Body {
    pub islands: Vec<usize>,
    pub height: f64,
}

/// What stands apart from the bed to the top. Such bodies fall over and warp one by one.
// Orca: PrintObjectSlice.cpp::groupingVolumes, which goes by the parts of the object
pub fn bodies(object: &PlacedObject<'_>) -> Vec<Body> {
    let islands = object.islands;
    let first = islands.get(LayerId::FIRST).map_or(0, |l| l.areas().len());
    let top_of = |layer: LayerId| object.context.plan[layer].print_z;
    if !object.has_parts {
        let top = islands.iter().rev().find(|(_, l)| !l.areas().is_empty());
        let height = top.map_or(0.0, |(id, _)| top_of(id));
        return vec![Body { islands: (0..first).collect(), height }];
    }
    // The set that each island of the current layer belongs to.
    let (mut sets, mut tops): (Sets, Vec<f64>) = (Sets::default(), Vec::new());
    let mut below: Vec<usize> = Vec::new();
    for (id, layer) in islands.iter() {
        let ids: Vec<usize> = layer.areas().iter().map(|_| sets.add()).collect();
        tops.resize(sets.len(), top_of(id));
        if let Some(under) = islands.below(id) {
            let boxes = RectIndex::new(under.areas().iter().map(|a| a.bounds()).collect());
            for (i, &own) in ids.iter().enumerate() {
                for j in boxes.near(layer.bounds(IslandId::from_index(i))) {
                    let other = below[j];
                    if sets.find(own) != sets.find(other) && touch(layer, i, under, j) {
                        sets.join(other, own);
                    }
                }
            }
        }
        below = ids;
    }
    // Sets go by their first member, so those that stand on the bed come first, in order.
    let mut out: BTreeMap<usize, Body> = BTreeMap::new();
    for island in 0..first {
        let body = out.entry(sets.find(island)).or_insert(Body { islands: Vec::new(), height: 0.0 });
        body.islands.push(island);
    }
    for (member, &top) in tops.iter().enumerate() {
        if let Some(body) = out.get_mut(&sets.find(member)) {
            body.height = body.height.max(top);
        }
    }
    out.into_values().collect()
}

fn touch(a: &IslandLayer, i: usize, b: &IslandLayer, j: usize) -> bool {
    let (Some(x), Some(y)) = (a.areas().get(i), b.areas().get(j)) else { return false };
    // Mostly one stands right on the other, which is quick to see.
    let inside = |p: Option<&rslicer_geometry::Point>, area: rslicer_geometry::ExPolygonRef<'_>| {
        p.is_some_and(|&p| area.contains(p))
    };
    inside(x.contour().first(), y) || inside(y.contour().first(), x) || x.overlaps(&y)
}

/// Disjoint sets.
#[derive(Default)]
pub struct Sets(Vec<usize>);

impl Sets {
    pub fn of(count: usize) -> Self {
        Self((0..count).collect())
    }

    fn add(&mut self) -> usize {
        self.0.push(self.0.len());
        self.0.len() - 1
    }

    fn len(&self) -> usize {
        self.0.len()
    }

    /// The smallest member of the set of `i`.
    pub fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    pub fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b)] = a.min(b);
    }

    /// The members of each set, by the smallest.
    pub fn groups(&mut self) -> Vec<Vec<usize>> {
        let mut out = vec![Vec::new(); self.0.len()];
        for i in 0..self.0.len() {
            out[self.find(i)].push(i);
        }
        out.retain(|g| !g.is_empty());
        out
    }
}

/// The width in mm of the brim for a body that stands on `areas`.
// Orca: Brim.cpp::configBrimWidthByVolumeGroups
pub fn width(object: &ObjectContext, moments: &Moments, bounds: Rect, height: f64) -> f64 {
    let Some((var_x, var_y, _)) = moments.covariance() else { return 0.0 };
    let area = moments.area() * MM_PER_UNIT * MM_PER_UNIT;
    // Second moments of area, against tipping over in Y and in X.
    let [about_x, about_y] = [var_y, var_x].map(|v| v * MM_PER_UNIT * MM_PER_UNIT * area);
    let size = [bounds.size().x, bounds.size().y].map(|s| s as f64 * MM_PER_UNIT);
    let tipping = (height / about_x * size[1]).max(height / about_y * size[0]) * height / 1920.0;
    let length = size[0].hypot(size[1]);
    let material = Material::of(object);
    let shrinking = length * 8.0 / material.thermal_length * height.min(30.0) / 30.0;
    let width = (tipping * fastest(object)).max(shrinking).min(18.0).min(1.5 * length) * material.adhesion;
    if width < 5.0 && width < 1.5 * length { 0.0 } else { width.min(18.0) }
}

/// The highest speed in mm/s that the object is printed with.
// Orca: Model.cpp::Model::findMaxSpeed
fn fastest(object: &ObjectContext) -> f64 {
    let of_region = object.regions.iter().flat_map(|r| {
        let s = &r.config.speed;
        [
            s.inner_wall_speed.at(0),
            s.outer_wall_speed.at(0),
            s.sparse_infill_speed.at(0),
            s.internal_solid_infill_speed.at(0),
            s.top_surface_speed.at(0),
        ]
    });
    let max = of_region.fold(object.config.support.support_speed.at(0), f64::max);
    if max > 0.0 { max } else { 250.0 }
}

struct Material {
    adhesion: f64,
    /// Longer things warp, in mm.
    thermal_length: f64,
}

impl Material {
    /// The worst of all materials of the walls.
    fn of(object: &ObjectContext) -> Self {
        let print: &PrintConfig = &object.print;
        let all = object.region_ids().map(|r| {
            let filament = object.filament(r, FlowRole::OuterWall);
            Self::named(&print.filament.filament_type.at(filament.index()))
        });
        all.reduce(|a, b| Self {
            adhesion: a.adhesion.max(b.adhesion),
            thermal_length: a.thermal_length.min(b.thermal_length),
        })
        .unwrap_or_else(|| Self::named(""))
    }

    // Orca: MaterialType.cpp::MaterialType::all
    fn named(name: &str) -> Self {
        let adhesion = match name {
            "FLEX" | "TPS" | "TPU" => 0.5,
            "PCTG" | "PET" | "PET-CF" | "PET-GF" | "PETG" => 2.0,
            _ => 1.0,
        };
        let family = name.split('-').next().unwrap_or_default();
        let thermal_length = match name {
            "FLEX" | "TPS" | "TPU" => 1000.0,
            "PC" | "PC-PBT" => 40.0,
            "PC-ABS" | "PC-CF" => 80.0,
            _ if matches!(family, "ABS" | "ASA" | "PA" | "PA6" | "PA11" | "PA12" | "PET" | "PETG") => 100.0,
            _ => 200.0,
        };
        Self { adhesion, thermal_length }
    }
}
