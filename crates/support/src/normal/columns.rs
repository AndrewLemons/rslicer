use rslicer_config::Step;
use rslicer_geometry::{AreaOps, EPSILON, EPSILON_MM, MultiPolygon, mm_to_units_f64};
use rslicer_print::{FlowRole, LayerId, SliceError};

use super::{Contact, Normal};
use crate::stack::{Kind, Slab};
use crate::util::{SQUARE, cut, layer_across_gap};

/// The least that moves an outline across the rounding of the integer grid, in units.
const MARGIN: f64 = EPSILON as f64;

impl Normal<'_> {
    /// Projects contacts down until they meet the object or the bed. Returns the slabs that stand on the object, and
    /// the area of support beside each layer of the object.
    // Orca: SupportMaterial.cpp::PrintObjectSupportMaterial::bottom_contact_layers_and_layer_support_areas
    pub fn columns(&self, contacts: &[Contact]) -> Result<(Vec<Slab>, Vec<MultiPolygon>), SliceError> {
        let layers = self.object.plan.layers();
        let highest = contacts.last().map_or(0.0, |c| c.slab.print_z);
        let on_bed_only = !self.covered.is_empty();
        let tops = self.job.par_layers(Step::Support, layers.len(), |id| {
            Ok(if on_bed_only || layers[id.index()].print_z > highest {
                MultiPolygon::new()
            } else {
                self.top_of(id.index())?
            })
        })?;
        let mut areas = vec![MultiPolygon::new(); layers.len()];
        let mut bottoms: Vec<Slab> = Vec::new();
        let mut projected = MultiPolygon::new();
        let mut above = contacts;
        for i in (0..layers.len().saturating_sub(1)).rev() {
            self.job.check()?;
            let first = above.partition_point(|c| c.slab.print_z <= layers[i].print_z - EPSILON_MM);
            let new = &above[first..];
            above = &above[..first];
            if !new.is_empty() {
                // Contacts are cut by the object, overhangs are not. Together they reach what is right below.
                let overhangs: Vec<MultiPolygon> = new.iter().map(|c| c.overhangs.offset(MARGIN)).collect();
                let new = new.iter().map(|c| &c.projection).chain(&overhangs);
                projected = new.chain([&projected]).collect::<Vec<_>>().merged();
            }
            if projected.is_empty() {
                continue;
            }
            let (bottom, snapped) = rayon::join(
                || self.bottom(i, &tops.as_slice()[i], &projected, contacts),
                || {
                    let grown;
                    let obstacle = match self.covered.get(i) {
                        Some(covered) => covered,
                        None => {
                            grown = self.input.island(i).offset(MARGIN);
                            &grown
                        }
                    };
                    self.shape.snap(&projected.difference(obstacle), obstacle)
                },
            );
            areas[i] = snapped.slice;
            projected = snapped.projection;
            if let Some((bottom, touched)) = bottom {
                // This slab takes the place of what was planned above.
                let touched = touched.offset(MARGIN);
                for (layer, area) in layers.iter().zip(&mut areas).skip(i + 1) {
                    if layer.print_z > bottom.print_z - EPSILON_MM {
                        break;
                    }
                    cut(area, &touched);
                }
                bottoms.push(bottom);
            }
        }
        bottoms.reverse();
        Ok((bottoms, areas))
    }

    /// The part of `layer` with nothing on it.
    // Orca: PrintObject.cpp::PrintObject::detect_surfaces_type
    fn top_of(&self, layer: usize) -> Result<MultiPolygon, SliceError> {
        let islands = self.input.island(layer);
        let Some(region) = self.object.region_ids().next() else { return Ok(MultiPolygon::new()) };
        let Some(upper) = self.input.islands.get(LayerId::from_index(layer + 1)) else {
            return Ok(islands.clone());
        };
        let top = islands.difference(upper.areas());
        if top.is_empty() {
            return Ok(top);
        }
        let width = self.object.flow(region, FlowRole::OuterWall, LayerId::from_index(layer))?.width();
        Ok(top.opened(mm_to_units_f64(width) / 10.0))
    }

    /// The slab on `top`, and the part of the top it rests on.
    // Orca: SupportMaterial.cpp::detect_bottom_contacts
    fn bottom(
        &self,
        layer: usize,
        top: &MultiPolygon,
        projected: &MultiPolygon,
        contacts: &[Contact],
    ) -> Option<(Slab, MultiPolygon)> {
        if top.is_empty() {
            return None;
        }
        let touched = top.intersection(projected);
        if touched.is_empty() {
            return None;
        }
        let (slicing, layers) = (&self.object.slicing, self.object.plan.layers());
        let gap = slicing.support_bottom.gap;
        let touching = self.params.bottom.touching;
        let bottom_z = layers[layer].print_z;
        let (print_z, height) = if !self.object.print.tower.independent_support_layer_height {
            let upper = &layers[layer_across_gap(&self.object.plan, layer, gap, false)];
            (upper.print_z, upper.height)
        } else if touching {
            (layers[layer + 1].print_z, layers[layer + 1].height)
        } else {
            let height = self.params.bottom_flow.height();
            (bottom_z + height + gap, height)
        };
        let mut slab = Slab {
            kind: Kind::BottomContact,
            print_z,
            bottom_z,
            height,
            bridging: !touching && self.object.config.surfaces.thick_bridges,
            area: touched.offset_with(mm_to_units_f64(self.params.base_flow.width()), SQUARE),
        };
        if !touching {
            // End where a top contact ends if one is close, instead of leaving a layer too thin to print between them.
            let min_height = self.params.min_layer_height;
            let first = contacts.partition_point(|c| c.slab.print_z <= print_z - min_height - EPSILON_MM);
            for contact in &contacts[first..] {
                if contact.slab.print_z >= print_z + min_height + EPSILON_MM {
                    break;
                }
                let thinner = print_z - contact.slab.print_z;
                if thinner <= 0.0 || height - thinner > min_height {
                    slab.print_z = contact.slab.print_z;
                    slab.height = height - thinner;
                    break;
                }
            }
        }
        Some((slab, touched))
    }
}
