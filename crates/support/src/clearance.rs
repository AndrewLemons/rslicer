//! Keeps support away from the object.

use std::sync::OnceLock;

use rayon::prelude::*;
use rslicer_geometry::{AreaOps, EPSILON_MM, MultiPolygon, mm_to_units_f64};
use rslicer_print::ObjectContext;

use crate::SupportInput;
use crate::bridges::overhanging;
use crate::overhang::Tip;
use crate::stack::Slab;
use crate::util::{SQUARE, cut};

/// Distance in mm to parts that are only above or below, and to tips, which support has to hold tightly.
const NARROW: f64 = 0.2;

/// What support has to stay clear of, by layer. Areas are made when first needed.
pub struct Clearance<'a> {
    object: &'a ObjectContext,
    input: &'a SupportInput<'a>,
    /// Islands with little stability of their own.
    tips: Vec<MultiPolygon>,
    gap_xy: f64,
    /// Gaps in Z, to the object above and below.
    gaps: [f64; 2],
    beside: Vec<OnceLock<MultiPolygon>>,
    above: Vec<OnceLock<MultiPolygon>>,
    bridges: Vec<OnceLock<MultiPolygon>>,
    /// Thickness of the threads of thick bridges, which hang down below their layer.
    thread: Option<f64>,
}

impl<'a> Clearance<'a> {
    pub fn new(object: &'a ObjectContext, input: &'a SupportInput<'a>, tips: &[&[Tip]], gap_xy: f64) -> Self {
        let layers = object.plan.len();
        let thick = object.config.surfaces.thick_bridges && !object.slicing.support_top.touching;
        let lazy = || (0..layers).map(|_| OnceLock::new()).collect();
        Self {
            object,
            input,
            tips: tips.iter().map(|tips| tips.iter().map(|t| t.area.as_ref()).collect()).collect(),
            gap_xy,
            gaps: [object.slicing.support_top.gap, object.slicing.support_bottom.gap],
            beside: lazy(),
            above: lazy(),
            bridges: lazy(),
            thread: thick.then(|| thread(object)),
        }
    }

    /// For support that is shaped by the object already, and only has to be cut where that is too close in Z.
    pub fn below_only(self) -> Self {
        Self { gap_xy: 0.0, gaps: [0.0, self.gaps[1]], ..self }
    }

    fn beside(&self, layer: usize) -> &MultiPolygon {
        self.beside[layer].get_or_init(|| {
            let islands = self.input.island(layer);
            let wide = mm_to_units_f64(self.gap_xy);
            match self.tips.get(layer) {
                Some(tips) if !tips.is_empty() => {
                    let (tip, rest): (Vec<_>, Vec<_>) = islands.iter().partition(|i| i.overlaps(tips));
                    let tip = tip.offset_with(mm_to_units_f64(NARROW), SQUARE);
                    rest.offset_with(wide, SQUARE).union(&tip)
                }
                _ => islands.offset_with(wide, SQUARE),
            }
        })
    }

    fn above(&self, layer: usize) -> &MultiPolygon {
        self.above[layer]
            .get_or_init(|| self.input.island(layer).offset_with(mm_to_units_f64(NARROW), SQUARE))
    }

    fn bridges(&self, layer: usize) -> &MultiPolygon {
        self.bridges[layer].get_or_init(|| {
            overhanging(self.object, self.input, layer).offset_with(mm_to_units_f64(self.gap_xy), SQUARE)
        })
    }

    /// Cuts the object out of `slabs`, with the Z gaps of support above and below.
    // Orca: SupportMaterial.cpp::PrintObjectSupportMaterial::trim_support_layers_by_object
    pub fn trim(&self, slabs: &mut [Slab]) {
        let layers = self.object.plan.layers();
        let lowest = self.object.slicing.raft.map_or(0.0, |r| r.contact_top) + EPSILON_MM;
        slabs.par_iter_mut().filter(|s| !s.area.is_empty() && s.print_z >= lowest).for_each(|slab| {
            let overlaps = |z: f64, height: f64| {
                (slab.print_z - z).abs() < EPSILON_MM
                    || slab.print_z < z && slab.print_z > z - height
                    || slab.print_z > z && slab.bottom_z < z - EPSILON_MM
            };
            let lowest = slab.line_bottom() - self.gaps[1] + EPSILON_MM;
            let highest = slab.print_z + self.gaps[0] - EPSILON_MM;
            let mut in_the_way = Vec::new();
            let mut i = layers.partition_point(|l| l.print_z < lowest);
            while let Some(layer) = layers.get(i).filter(|l| l.bottom_z() <= highest) {
                let beside = overlaps(layer.print_z, layer.height);
                in_the_way.push(if beside { self.beside(i) } else { self.above(i) });
                i += 1;
            }
            if let Some(thread) = self.thread {
                while layers.get(i).is_some_and(|l| l.print_z - thread <= highest) {
                    in_the_way.push(self.bridges(i));
                    i += 1;
                }
            }
            let bounds = slab.area.bounds();
            in_the_way.retain(|a| a.bounds().intersects(bounds));
            if !in_the_way.is_empty() {
                slab.area = slab.area.difference(&in_the_way);
            }
        });
    }
}

/// Mean diameter of the threads of thick bridges, in mm.
// Orca: PrintRegion.cpp::PrintRegion::bridging_height_avg
pub fn thread(object: &ObjectContext) -> f64 {
    let sum: f64 = object
        .region_ids()
        .map(|id| {
            use rslicer_print::FlowRole::{InnerWall, SolidInfill, SparseInfill};
            let nozzles = [InnerWall, SparseInfill, SolidInfill]
                .map(|role| object.tools.nozzle(object.filament(id, role)).diameter);
            nozzles.iter().sum::<f64>() / 3.0 * object.region(id).shells.bridge_flow.max(0.0).sqrt()
        })
        .sum();
    sum / object.regions.len().max(1) as f64
}

/// Cuts the base out of contacts it cannot share the height with.
pub fn cut_contacts(slab: &mut Slab, contacts: &[&Slab]) {
    let areas: Vec<&MultiPolygon> = contacts.iter().map(|c| &c.area).filter(|a| !a.is_empty()).collect();
    match areas.as_slice() {
        [] => {}
        [area] => cut(&mut slab.area, &area.snug()),
        _ => slab.area = slab.area.difference(&areas.snug()),
    }
}
