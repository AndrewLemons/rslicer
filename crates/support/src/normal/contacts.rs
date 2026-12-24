use rayon::prelude::*;
use rslicer_config::Step;
use rslicer_geometry::{AreaOps, EPSILON_MM, MultiPolygon, mm_to_units_f64};
use rslicer_print::{FlowRole, LayerId, SliceError};

use super::{Contact, Normal};
use crate::bridges::overhanging;
use crate::clearance::thread;
use crate::overhang::Overhangs;
use crate::stack::{Kind, Slab};
use crate::util::{SQUARE, add, cut, layer_across_gap};
use rslicer_config::enums::SupportStyle;

impl Normal<'_> {
    /// The slabs right below overhangs, by height. Those with a gap to the object have no thickness yet.
    // Orca: SupportMaterial.cpp::PrintObjectSupportMaterial::top_contact_layers
    pub fn contacts(&self, overhangs: &[Overhangs]) -> Result<Vec<Contact>, SliceError> {
        let first = usize::from(self.object.slicing.raft.is_none());
        let widths = |layer: LayerId| {
            let width = |region| self.object.flow(region, FlowRole::OuterWall, layer).map(|f| f.width());
            self.object.region_ids().map(width).try_fold(f64::INFINITY, |min, w| w.map(|w| min.min(w)))
        };
        let found = self.job.par_layers(Step::Support, overhangs.len(), |id| {
            if id.index() < first {
                return Ok(Vec::new());
            }
            Ok(self.contact(id.index(), &overhangs[id.index()], mm_to_units_f64(widths(id)?)))
        })?;
        Ok(self.merge(found.into_vec().into_iter().flatten().collect()))
    }

    /// Contacts below `layer`. `width` is that of the thinnest outer wall.
    // Orca: SupportMaterial.cpp::detect_contacts and fill_contact_layer
    fn contact(&self, layer: usize, found: &Overhangs, width: f64) -> Vec<Contact> {
        let (object, input) = (self.object, self.input);
        let islands = input.island(layer);
        let mut overhangs = found.areas.clone();
        let mut obstacle = MultiPolygon::new();
        let mut area;
        if layer == 0 {
            let expansion = mm_to_units_f64(object.config.support.raft_expansion);
            area = if expansion > 0.0 { overhangs.offset(expansion) } else { overhangs.clone() };
        } else {
            let covered = self.covered.get(layer).filter(|c| !c.is_empty());
            obstacle = match covered {
                Some(covered) => input.island(layer - 1).union(covered),
                None => input.island(layer - 1).clone(),
            };
            area = overhangs.intersection(islands);
            if let Some(enforcer) = input.enforcer(layer) {
                // The margin keeps contacts from forming along steep walls.
                let mut enforced = islands
                    .intersection(enforcer)
                    .difference(&input.island(layer - 1).offset_with(0.05 * width, SQUARE));
                if let Some(covered) = covered {
                    cut(&mut enforced, covered);
                }
                add(&mut area, enforced.clone());
                add(&mut overhangs, enforced);
            }
            cut(&mut area, &obstacle);
        }
        // What was dropped leaves an empty contact. It has no purpose, but layers end there in the reference too.
        if overhangs.is_empty() && area.is_empty() && !found.dropped {
            return Vec::new();
        }
        let slabs = self.contact_heights(layer);
        if slabs.is_empty() {
            return Vec::new();
        }

        let snapped = self.shape.snap(&area, &obstacle);
        let sparse = self.params.style != SupportStyle::Snug && layer > 0 && !self.params.top.touching;
        let area = if sparse {
            // Lines that reach less than their width over the layer below hold themselves well enough with the base.
            let lower = input.island(layer - 1).offset_twice(-0.5 * width, 1.1 * width, SQUARE);
            let dense = overhangs.difference(&lower);
            if dense.is_empty() {
                dense
            } else {
                let dense = dense.offset(0.1 * width).difference(&obstacle).intersection(&snapped.projection);
                self.shape.snap_open(&dense, &obstacle)
            }
        } else {
            snapped.slice
        };
        slabs
            .into_iter()
            .map(|slab| Contact {
                slab: Slab { area: area.clone(), ..slab },
                projection: snapped.projection.clone(),
                overhangs: overhangs.clone(),
            })
            .collect()
    }

    /// Where the contacts of `layer` go: below its lines, and lower where these are thick threads. None if there is no
    /// room.
    // Orca: SupportMaterial.cpp::new_contact_layer
    fn contact_heights(&self, layer: usize) -> Vec<Slab> {
        let (slicing, layers) = (&self.object.slicing, self.object.plan.layers());
        let slab = |bottom_z: f64, print_z: f64| Slab::new(Kind::TopContact, bottom_z, print_z);
        if layer == 0 {
            return slicing.raft.iter().map(|r| slab(r.interface_top, r.contact_top)).collect();
        }
        if slicing.support_top.touching {
            let lower = &layers[layer - 1];
            let bottom = layer.checked_sub(2).map_or(slicing.object_bottom(), |i| layers[i].print_z);
            return vec![Slab { height: lower.height, ..slab(bottom, layers[layer].bottom_z()) }];
        }
        let independent = self.object.print.tower.independent_support_layer_height;
        let gap = slicing.support_top.gap;
        let mut contact = if independent {
            let z = layers[layer].bottom_z() - gap;
            slab(z, z)
        } else {
            let synced = &layers[layer_across_gap(&self.object.plan, layer, gap, true)];
            slab(synced.print_z - synced.height, synced.print_z)
        };
        if contact.print_z < slicing.first_layer_height - EPSILON_MM {
            return Vec::new();
        }
        let raft = slicing.raft.filter(|r| r.base_layers + r.interface_layers > 1);
        let lowest = raft.map_or(slicing.first_layer_height, |r| r.contact_top);
        let min_height = self.params.min_layer_height;
        let is_low = contact.print_z < lowest + min_height;
        if is_low {
            contact = raft.map_or(slab(0.0, lowest), |r| Slab {
                height: r.contact_height,
                ..slab(r.interface_top, r.contact_top)
            });
        }
        let mut out = vec![contact];
        if independent
            && self.object.config.surfaces.thick_bridges
            && !overhanging(self.object, self.input, layer).is_empty()
        {
            let z = layers[layer].print_z - thread(self.object) - gap;
            let z = if is_low && z >= lowest { lowest } else { z };
            if z >= lowest && z < out[0].print_z - EPSILON_MM {
                out.push(slab(if z == slicing.first_layer_height { 0.0 } else { z }, z));
            }
        }
        out
    }

    /// Sorts contacts by height, and makes one of those closer than the least layer height.
    // Orca: SupportMaterial.cpp::merge_contact_layers
    fn merge(&self, mut contacts: Vec<Contact>) -> Vec<Contact> {
        contacts.sort_by(|a, b| a.slab.print_z.total_cmp(&b.slab.print_z));
        let first_height = self.object.slicing.first_layer_height;
        let min_height = self.params.min_layer_height;
        let mut groups: Vec<Vec<Contact>> = Vec::new();
        for contact in contacts {
            let z = contact.slab.print_z;
            let is_first = z < first_height + min_height - EPSILON_MM;
            match groups.last_mut() {
                Some(group)
                    if is_first
                        || z < group[0].slab.print_z + min_height + EPSILON_MM
                            && group[0].slab.print_z >= first_height + min_height - EPSILON_MM =>
                {
                    group.push(contact);
                }
                _ => groups.push(vec![contact]),
            }
        }
        let join = |group: Vec<Contact>| {
            let mut slab = group[0].slab.clone();
            if slab.print_z < first_height + min_height - EPSILON_MM {
                slab = Slab::new(Kind::TopContact, 0.0, first_height);
            }
            if group.len() == 1 {
                let only = group.into_iter().next().expect("one contact");
                return Contact { slab: Slab { area: only.slab.area, ..slab }, ..only };
            }
            let all = |get: fn(&Contact) -> &MultiPolygon| group.iter().map(get).collect::<Vec<_>>().merged();
            Contact {
                slab: Slab { area: all(|c| &c.slab.area), ..slab },
                projection: all(|c| &c.projection),
                overhangs: all(|c| &c.overhangs),
            }
        };
        groups.into_par_iter().map(join).collect()
    }
}

/// Leaves a gap where a thick bottom contact takes the height of a top contact, rather than printing both.
// Orca: SupportMaterial.cpp::PrintObjectSupportMaterial::trim_top_contacts_by_bottom_contacts
pub fn cut_by_bottoms(tops: &mut [Slab], bottoms: &[Slab]) {
    tops.par_iter_mut().for_each(|top| {
        let end = bottoms.partition_point(|b| b.line_bottom() - EPSILON_MM <= top.bottom_z);
        let overlapping = |b: &&Slab| top.print_z < b.print_z + EPSILON_MM;
        let areas: Vec<&MultiPolygon> =
            bottoms[..end].iter().rev().take_while(overlapping).map(|b| &b.area).collect();
        if !areas.is_empty() {
            top.area = top.area.difference(&areas);
        }
    });
}
